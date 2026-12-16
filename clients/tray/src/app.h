#pragma once

#include <QtGui/QGuiApplication>
#include <memory>

namespace freefall {

// A QApplication (Qt Widgets) behind the QGuiApplication interface.
std::unique_ptr<QGuiApplication> trayApplicationNew();

}
