#include "freefall-tray/src/overlay.h"
#include "freefall-tray/src/desktop.h"

#include <QtCore/QMargins>
#include <QtGui/QAccessible>
#include <QtGui/QGuiApplication>
#include <QtGui/QScreen>
#include <QtGui/QWindow>

#ifdef FREEFALL_LAYER_SHELL
#include <LayerShellQt/window.h>
#include <cstring>
#include <wayland-client.h>
#endif

#ifdef Q_OS_WIN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#ifndef WDA_EXCLUDEFROMCAPTURE
#define WDA_EXCLUDEFROMCAPTURE 0x00000011
#endif
#endif

namespace freefall {

#ifndef Q_OS_WIN
namespace {

bool onWayland()
{
  return QGuiApplication::platformName().startsWith(QLatin1String("wayland"));
}

#ifdef FREEFALL_LAYER_SHELL
void announced(void* data, wl_registry*, uint32_t, const char* interface, uint32_t)
{
  if (std::strcmp(interface, "zwlr_layer_shell_v1") == 0) {
    *static_cast<bool*>(data) = true;
  }
}

void withdrawn(void*, wl_registry*, uint32_t) {}

// Asks the compositor once, on a connection of its own (Qt's is left
// alone), whether it offers the layer shell. GNOME does not.
bool compositorHasLayerShell()
{
  static const bool offered = [] {
    bool found = false;
    wl_display* display = wl_display_connect(nullptr);
    if (!display) {
      return false;
    }
    static const wl_registry_listener listener = { announced, withdrawn };
    wl_registry* registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &listener, &found);
    wl_display_roundtrip(display);
    wl_registry_destroy(registry);
    wl_display_disconnect(display);
    return found;
  }();
  return offered;
}
#endif

}
#endif

bool overlayLayerShell()
{
#ifdef FREEFALL_LAYER_SHELL
  return onWayland() && compositorHasLayerShell();
#else
  return false;
#endif
}

bool overlayAccessibilityActive()
{
  return QAccessible::isActive();
}

QString overlayPrimaryScreen()
{
  const QScreen* screen = QGuiApplication::primaryScreen();
  return screen ? screen->name() : QString();
}

bool overlayPrepare(QObject* object, int kind)
{
  auto* window = qobject_cast<QWindow*>(object);
  if (!window) {
    return false;
  }
#ifdef Q_OS_WIN
  Q_UNUSED(kind);
  // Freefall's own screenshots never show its windows (Windows 10 2004+;
  // older systems ignore the flag and show them).
  SetWindowDisplayAffinity(reinterpret_cast<HWND>(window->winId()), WDA_EXCLUDEFROMCAPTURE);
  return true;
#else
  if (kind == 2 || !onWayland()) {
    // X11: Qt's override-redirect and input flags do it.
    return true;
  }
#ifdef FREEFALL_LAYER_SHELL
  if (!compositorHasLayerShell()) {
    return false;
  }
  // Since Qt 6.5 LayerShellQt needs no global switch: getting the layer
  // window before the window's platform surface exists makes it a layer
  // surface (QML shows these windows only after this).
  using Layer = LayerShellQt::Window;
  auto* layer = Layer::get(window);
  if (!layer) {
    return false;
  }
  layer->setLayer(Layer::LayerOverlay);
  layer->setScope(QStringLiteral("freefall-overlay"));
  layer->setKeyboardInteractivity(Layer::KeyboardInteractivityNone);
  layer->setActivateOnShow(false);
  if (kind == 1) {
    layer->setAnchors(Layer::Anchors(Layer::AnchorTop | Layer::AnchorLeft));
    layer->setExclusiveZone(0);
  } else {
    layer->setAnchors(
      Layer::Anchors(Layer::AnchorTop | Layer::AnchorBottom | Layer::AnchorLeft | Layer::AnchorRight));
    // Over panels too.
    layer->setExclusiveZone(-1);
  }
  return true;
#else
  return false;
#endif
#endif
}

void overlayPlace(QObject* object, int x, int y)
{
#ifdef FREEFALL_LAYER_SHELL
  auto* window = qobject_cast<QWindow*>(object);
  if (window && onWayland()) {
    if (auto* layer = LayerShellQt::Window::get(window)) {
      layer->setMargins(QMargins(x, y, 0, 0));
    }
  }
#else
  Q_UNUSED(object);
  Q_UNUSED(x);
  Q_UNUSED(y);
#endif
}

// The pill never takes the keyboard when it appears; a tap of push to talk
// hands it over: it may take focus now (Wayland: on demand), and is
// activated with the compositor's token when there is one.
void overlayFocus(QObject* object, const QString& token)
{
  auto* window = qobject_cast<QWindow*>(object);
  if (!window) {
    return;
  }
  window->setFlag(Qt::WindowDoesNotAcceptFocus, false);
#ifdef FREEFALL_LAYER_SHELL
  if (onWayland()) {
    if (auto* layer = LayerShellQt::Window::get(window)) {
      layer->setKeyboardInteractivity(LayerShellQt::Window::KeyboardInteractivityOnDemand);
    }
  }
#endif
  desktopActivate(window, token);
#ifdef Q_OS_WIN
  // Changing a flag can make Qt re-create the native window: keep the pill
  // out of Freefall's own screenshots all the same.
  SetWindowDisplayAffinity(reinterpret_cast<HWND>(window->winId()), WDA_EXCLUDEFROMCAPTURE);
#endif
}

}
