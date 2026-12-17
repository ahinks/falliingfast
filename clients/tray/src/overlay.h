#pragma once

#include <QtCore/QObject>

namespace freefall {

// Sets up one of the app's windows before it is first shown. kind 0: a
// screen's overlay (click-through, every edge), 1: a confirm pill (takes
// input), 2: the popover. False when this desktop has no overlay layer.
bool overlayPrepare(QObject* window, int kind);

// A pill's place on its screen in logical pixels (Wayland layer surfaces).
void overlayPlace(QObject* window, int x, int y);

// Built with LayerShellQt and running on Wayland.
bool overlayLayerShell();

}
