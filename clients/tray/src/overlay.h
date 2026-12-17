#pragma once

#include <QtCore/QObject>
#include <QtCore/QString>

namespace freefall {

// Sets up one of the app's windows before it is first shown. kind 0: a
// screen's overlay (click-through, every edge), 1: a confirm pill (takes
// input), 2: the popover. False when this desktop has no overlay layer.
bool overlayPrepare(QObject* window, int kind);

// A pill's place on its screen in logical pixels (Wayland layer surfaces).
void overlayPlace(QObject* window, int x, int y);

// Running on Wayland, built with LayerShellQt, and the compositor offers
// the layer shell (zwlr_layer_shell_v1).
bool overlayLayerShell();

// A screen reader or other assistive technology is on.
bool overlayAccessibilityActive();

// The primary screen's name ("" when there is none).
QString overlayPrimaryScreen();

// Lets a pill window take the keyboard and activates it (with the
// compositor's activation token, or "").
void overlayFocus(QObject* window, const QString& token);

}
