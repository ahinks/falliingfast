#include "freefall-tray/src/app.h"

#include <QtCore/QTimer>
#include <QtGui/QClipboard>
#include <QtWidgets/QApplication>

#include <string>
#include <vector>

namespace freefall {

std::unique_ptr<QGuiApplication> trayApplicationNew(const rust::Vec<rust::String>& args)
{
  // Qt keeps references to argc and argv for the application's lifetime.
  static std::vector<std::string> storage;
  static std::vector<char*> argv;
  static int argc = 0;
  storage.clear();
  argv.clear();
  for (const auto& arg : args) {
    storage.emplace_back(std::string(arg));
  }
  if (storage.empty()) {
    storage.emplace_back("freefall-tray");
  }
  for (auto& arg : storage) {
    argv.push_back(arg.data());
  }
  argv.push_back(nullptr);
  argc = static_cast<int>(storage.size());
  auto app = std::make_unique<QApplication>(argc, argv.data());
  // The popover hides and shows; only Quit ends the app.
  app->setQuitOnLastWindowClosed(false);
  // The Wayland app id, which the portals and Plasma match to the
  // freefall-tray.desktop entry.
  QGuiApplication::setDesktopFileName(QStringLiteral("freefall-tray"));
  return app;
}

void copyToClipboard(const QString& text, int clearAfterMs)
{
  auto* clipboard = QGuiApplication::clipboard();
  if (!clipboard) {
    return;
  }
  clipboard->setText(text);
  if (clearAfterMs > 0) {
    // Single shot: nothing runs while nothing was copied.
    QTimer::singleShot(clearAfterMs, qApp, [text]() {
      if (auto* now = QGuiApplication::clipboard(); now && now->text() == text) {
        now->clear();
      }
    });
  }
}

}
