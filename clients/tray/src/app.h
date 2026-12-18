#pragma once

#include <QtCore/QString>
#include <QtGui/QGuiApplication>
#include <memory>

#include "rust/cxx.h"

namespace freefall {

// A QApplication (Qt Widgets) behind the QGuiApplication interface, made with
// the process's arguments. Closing the last window does not quit it.
std::unique_ptr<QGuiApplication> trayApplicationNew(const rust::Vec<rust::String>& args);

// Puts `text` on the clipboard (a Copy button in Settings; what it copies
// can be a secret, so nothing else keeps it).
void copyToClipboard(const QString& text);

}
