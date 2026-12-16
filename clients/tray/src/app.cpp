#include "freefall-tray/src/app.h"

#include <QtWidgets/QApplication>

namespace freefall {

std::unique_ptr<QGuiApplication> trayApplicationNew()
{
  // Qt keeps references to argc and argv for the application's lifetime.
  static int argc = 1;
  static char name[] = "freefall-tray";
  static char* argv[] = { name, nullptr };
  return std::make_unique<QApplication>(argc, argv);
}

}
