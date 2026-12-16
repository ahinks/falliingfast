// The tray icon and an empty glass popover. The Look tokens (Liquid Glass,
// Smoked glass) and the popover's content replace this placeholder glass.
import QtQuick
import Qt.labs.platform as Platform

Window {
    id: popover
    title: "Freefall"
    width: 360
    height: 480
    visible: false
    color: "transparent"
    flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint

    function toggle() {
        if (visible) {
            hide();
        } else {
            show();
            raise();
            requestActivate();
        }
    }

    onActiveChanged: if (!active) hide()

    Rectangle {
        anchors.fill: parent
        radius: 18
        color: Qt.rgba(22 / 255, 23 / 255, 31 / 255, 0.58)
        border.width: 1
        border.color: Qt.rgba(1, 1, 1, 0.1)
        Accessible.role: Accessible.Pane
        Accessible.name: "Freefall"
    }

    Platform.SystemTrayIcon {
        visible: available
        icon.source: "icons/tray.svg"
        tooltip: "Freefall"
        onActivated: reason => {
            if (reason === Platform.SystemTrayIcon.Trigger)
                popover.toggle();
        }

        menu: Platform.Menu {
            Platform.MenuItem {
                text: "Open Freefall"
                onTriggered: popover.toggle()
            }
            Platform.MenuItem {
                text: "Quit Freefall"
                onTriggered: Qt.quit()
            }
        }
    }
}
