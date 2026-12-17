// The tray icon and the glass popover. The assistants' side (ui.rs) holds
// the state; this window only shows it and passes requests on.
import QtQuick
import Qt.labs.platform as Platform
// The module's own C++ types (AssistantsModel); qmllint finds them in the
// build's module folder (make test-tray).
import org.freefall.tray

Window {
    id: popoverWindow
    title: "Freefall"
    // The glass plus the room its shadow takes around it.
    width: popover.width + theme.shadowMargins[0] + theme.shadowMargins[2]
    height: popover.implicitHeight + theme.shadowMargins[1] + theme.shadowMargins[3]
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

    onActiveChanged: if (!active)
        hide()

    AssistantsModel {
        id: backend
    }

    Theme {
        id: theme
        look: backend.look
        systemDark: Application.styleHints.colorScheme === Qt.ColorScheme.Dark
    }

    // A click on the shadow, outside the glass, closes the popover.
    MouseArea {
        anchors.fill: parent
        onClicked: popoverWindow.hide()
    }

    Popover {
        id: popover
        x: theme.shadowMargins[0]
        y: theme.shadowMargins[1]
        width: 360
        height: implicitHeight
        theme: theme
        cards: JSON.parse(backend.cards || "[]")
        mode: backend.mode
        privateMode: backend.privateMode
        targetName: backend.targetName
        driveConsent: backend.driveConsent
        drivePlatform: backend.drivePlatform
        refusal: backend.refusal
        headline: backend.headline
        headlineTone: backend.headlineTone
        onSubmitted: text => backend.submit(text)
        onModePicked: mode => backend.setMode(mode)
        onPrivateToggled: on => backend.setPrivate(on)
        onStopRequested: aid => backend.stop(aid)
        onCloseRequested: aid => backend.close(aid)
        onCardHovered: (aid, hovered) => backend.hover(aid, hovered)

        // Clicks on the glass stay on the glass.
        MouseArea {
            z: -1
            anchors.fill: parent
        }
    }

    // Runs only while an extra assistant counts down to its automatic close.
    Timer {
        interval: Math.max(1, backend.nextCloseMs)
        running: backend.nextCloseMs >= 0
        repeat: true
        onTriggered: backend.tick()
    }

    Component.onCompleted: backend.start()

    Platform.SystemTrayIcon {
        visible: available
        icon.source: "icons/tray.svg"
        tooltip: "Freefall"
        onActivated: reason => {
            if (reason === Platform.SystemTrayIcon.Trigger)
                popoverWindow.toggle();
        }

        menu: Platform.Menu {
            Platform.MenuItem {
                text: "Open Freefall"
                onTriggered: popoverWindow.toggle()
            }
            Platform.MenuItem {
                text: "Quit Freefall"
                onTriggered: Qt.quit()
            }
        }
    }
}
