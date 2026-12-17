#include "freefall-tray/src/desktop.h"

#include <QtCore/QRect>
#include <QtGui/QGuiApplication>
#include <QtGui/QRegion>
#include <QtGui/QWindow>

#include <algorithm>
#include <cmath>

#ifdef FREEFALL_KWINDOWSYSTEM
#include <KWindowEffects>
#include <KWindowSystem>
#endif

namespace freefall {

namespace {

// A rectangle with rounded corners as a region: two crossed bands and a
// circle in each corner.
QRegion rounded(const QRect& r, int radius)
{
  radius = std::min({ radius, r.width() / 2, r.height() / 2 });
  if (radius <= 0) {
    return QRegion(r);
  }
  QRegion region(r.adjusted(radius, 0, -radius, 0));
  region += QRegion(r.adjusted(0, radius, 0, -radius));
  const QRect corner(0, 0, 2 * radius, 2 * radius);
  region += QRegion(corner.translated(r.left(), r.top()), QRegion::Ellipse);
  region += QRegion(corner.translated(r.right() + 1 - 2 * radius, r.top()), QRegion::Ellipse);
  region += QRegion(corner.translated(r.left(), r.bottom() + 1 - 2 * radius), QRegion::Ellipse);
  region += QRegion(corner.translated(r.right() + 1 - 2 * radius, r.bottom() + 1 - 2 * radius),
                    QRegion::Ellipse);
  return region;
}

} // namespace

QString desktopPlatformName()
{
  return QGuiApplication::platformName();
}

bool desktopKWinBlur()
{
#ifdef FREEFALL_KWINDOWSYSTEM
  const QString platform = QGuiApplication::platformName();
  if (!platform.startsWith(QLatin1String("wayland")) && platform != QLatin1String("xcb")) {
    return false;
  }
  return KWindowEffects::isEffectAvailable(KWindowEffects::BlurBehind);
#else
  return false;
#endif
}

bool desktopBlurBehind(QObject* object, double x, double y, double w, double h, double radius)
{
#ifdef FREEFALL_KWINDOWSYSTEM
  auto* window = qobject_cast<QWindow*>(object);
  if (!window) {
    return false;
  }
  const QRect glass(int(std::lround(x)), int(std::lround(y)), int(std::lround(w)), int(std::lround(h)));
  KWindowEffects::enableBlurBehind(window, true, rounded(glass, int(std::lround(radius))));
  return true;
#else
  Q_UNUSED(object);
  Q_UNUSED(x);
  Q_UNUSED(y);
  Q_UNUSED(w);
  Q_UNUSED(h);
  Q_UNUSED(radius);
  return false;
#endif
}

std::size_t desktopWindowHandle(QObject* object)
{
  auto* window = qobject_cast<QWindow*>(object);
  return window ? static_cast<std::size_t>(window->winId()) : 0;
}

double desktopPixelRatio(QObject* object)
{
  auto* window = qobject_cast<QWindow*>(object);
  return window ? window->devicePixelRatio() : 1.0;
}

void desktopActivate(QObject* object, const QString& token)
{
  auto* window = qobject_cast<QWindow*>(object);
  if (!window) {
    return;
  }
#ifdef FREEFALL_KWINDOWSYSTEM
  if (!token.isEmpty()) {
    KWindowSystem::setCurrentXdgActivationToken(token);
  }
#else
  Q_UNUSED(token);
#endif
  window->show();
  window->raise();
  window->requestActivate();
#ifdef FREEFALL_KWINDOWSYSTEM
  if (!token.isEmpty()) {
    KWindowSystem::activateWindow(window);
  }
#endif
}

}
