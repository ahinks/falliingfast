// The tray icon, the glass popover and the companion overlay. The
// assistants' side (ui.rs) holds the state and the desktop's side
// (desktop.rs) the platform; these windows only show it and pass requests on.
pragma ComponentBehavior: Bound
import QtQuick
import Qt.labs.platform as Platform
// The module's own C++ types (AssistantsModel, OverlayHost, Desktop); qmllint
// finds them in the build's module folder (make test-tray).
import org.freefall.tray

Window {
    id: popoverWindow
    title: "Falling Fast"
    // The glass plus the room its shadow takes around it.
    width: popover.width + popoverTheme.shadowMargins[0] + popoverTheme.shadowMargins[2]
    height: popover.implicitHeight + popoverTheme.shadowMargins[1] + popoverTheme.shadowMargins[3]
    visible: false
    color: "transparent"
    flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint

    // What is behind the glass: "KWin", "Acrylic" or "TintOnly" (the
    // platform answers once the window is on screen).
    property string blurKind: "TintOnly"
    readonly property var overlayView: JSON.parse(backend.overlay || "{}")
    // Some assistant is acting: Esc twice is watched, and the popover hides
    // (when the companion floats).
    readonly property bool acting: overlayView.acting || false

    // A toggle (tray icon, a tap of the push to talk key). The tray click
    // that first took the focus from an open popover closes it, so it does
    // not open again at once.
    function toggle(token: string) {
        if (visible) {
            hide();
        } else if (desktop.toggleOpens(false)) {
            open(token);
        }
    }

    function open(token: string) {
        desktop.refreshMotion();
        backend.refreshSettings();
        desktop.activate(popoverWindow, token);
    }

    function applyBlur() {
        if (visible)
            blurKind = desktop.blur(popoverWindow, Qt.rect(popover.x, popover.y, popover.width, popover.height), popoverTheme.radius, popoverTheme.smoked);
    }

    onActiveChanged: if (!active && visible) {
        hide();
        desktop.popoverHidden(true);
    }
    onVisibleChanged: {
        if (visible)
            applyBlur();
        else
            // The consent sheet does not wait for the popover's next opening.
            popover.consentAsked = false;
        if (benchOn) {
            backend.benchNote(visible ? "popover-shown" : "popover-hidden");
            benchFirstFrame = visible;
        }
    }
    onHeightChanged: applyBlur()
    onActingChanged: desktop.watchEscape(acting)

    // The benchmark (freefall-tray --fake --bench) times a tap to the
    // popover's first frame on screen. Off otherwise: no handler runs.
    property bool benchFirstFrame: false
    readonly property bool benchOn: backend.benchOn()
    Connections {
        target: popoverWindow
        enabled: popoverWindow.benchFirstFrame
        function onFrameSwapped() {
            popoverWindow.benchFirstFrame = false;
            backend.benchNote("popover-frame");
        }
    }

    AssistantsModel {
        id: backend
        // A missing key: Settings opens with the plain message.
        onSettingsNeeded: settingsWindow.open()
        onAppsListed: json => targetMenu.offer(json)
        onBenchQuit: Qt.quit()
    }

    OverlayHost {
        id: host
    }

    // Quitting while the key is held: the microphone is let go of.
    Connections {
        target: Qt.application
        function onAboutToQuit() {
            backend.listenCancel();
            // The HTTP server for other apps goes with the app.
            backend.shutdown();
        }
    }

    Desktop {
        id: desktop
        // A tap then hands the keyboard to the lowest-numbered pill.
        pillFloating: overlay.pillShowing
        onTalkTapped: token => popoverWindow.toggle(token)
        onPillFocusRequested: token => {
            if (!overlay.focusLowestPill(token))
                popoverWindow.toggle(token);
        }
        // The microphone opens while the key is held, and shows in the
        // popover's header and the tray icon while it is open.
        onTalkStarted: {
            backend.listenStart();
            if (!popoverWindow.visible)
                popoverWindow.open("");
        }
        onTalkEnded: backend.listenEnd()
        onStopPressed: backend.stopAll()
    }

    // Drops, pills, bubbles and ink over every app, one window per screen.
    Overlay {
        id: overlay
        // The overlay has no blur behind it: its own theme keeps the
        // stronger floor.
        theme: overlayTheme
        view: popoverWindow.overlayView
        confirmSeconds: backend.confirmSeconds
        popover: popoverWindow
        // Wayland needs LayerShellQt and a compositor with the layer shell
        // (GNOME has none). Without it nothing floats, the popover stays
        // open and shows the drops' words and the pills.
        available: desktop.overlaySupported()
        primaryName: () => host.primaryScreen()
        assistiveCheck: () => host.accessibilityActive()
        onAnswered: (aid, confirmId, approved) => backend.answer(aid, confirmId, approved)
        onWindowCreated: (window, kind) => host.prepare(window, kind)
        onPillPlaced: (window, x, y) => host.place(window, x, y)
        onPillFocusRequested: (window, token) => host.focus(window, token)
        onScreensJsonChanged: backend.setScreens(screensJson, Qt.platform.pluginName)
    }

    Theme {
        id: popoverTheme
        look: backend.look
        systemDark: Application.styleHints.colorScheme === Qt.ColorScheme.Dark
        reduceMotion: desktop.reduceMotion
        // With blur behind it the glass is clearer (a lighter floor).
        blurBehind: popoverWindow.blurKind !== "TintOnly"
        onSmokedChanged: popoverWindow.applyBlur()
    }

    Theme {
        id: overlayTheme
        look: backend.look
        systemDark: popoverTheme.systemDark
        reduceMotion: desktop.reduceMotion
    }

    Theme {
        id: settingsTheme
        look: backend.look
        systemDark: popoverTheme.systemDark
        reduceMotion: desktop.reduceMotion
        // With blur behind it the glass is clearer, as the popover's.
        blurBehind: settingsWindow.blurKind !== "TintOnly"
        onSmokedChanged: settingsWindow.applyBlur()
    }

    // A click on the shadow, outside the glass, closes the popover.
    MouseArea {
        anchors.fill: parent
        onClicked: popoverWindow.hide()
    }

    Popover {
        id: popover
        x: popoverTheme.shadowMargins[0]
        y: popoverTheme.shadowMargins[1]
        width: 360
        height: implicitHeight
        theme: popoverTheme
        cards: JSON.parse(backend.cards || "[]")
        mode: backend.mode
        privateMode: backend.privateMode
        targetName: backend.targetName
        driveConsent: backend.driveConsent
        drivePlatform: backend.drivePlatform
        typingStopsDrive: desktop.typingStopsDrive()
        refusal: backend.refusal
        headline: backend.headline
        headlineTone: backend.headlineTone
        listening: backend.listening
        keysProblem: desktop.keysProblem
        companionInside: !overlay.available
        companionNote: desktop.companionNote()
        drops: popoverWindow.overlayView.drops || []
        pills: popoverWindow.overlayView.pills || []
        confirmSeconds: backend.confirmSeconds
        assistiveCheck: () => host.accessibilityActive()
        activity: JSON.parse(backend.activity || "[]")
        onActivityCleared: backend.clearActivity()
        onSubmitted: text => backend.submit(text)
        onModePicked: mode => backend.setMode(mode)
        onDriveLockedPicked: backend.driveLocked()
        onDriveConsentGiven: backend.giveDriveConsent()
        onPrivateToggled: on => backend.setPrivate(on)
        onChooseTarget: backend.listApps()
        onStopRequested: aid => backend.stop(aid)
        onCloseRequested: aid => backend.close(aid)
        onCardHovered: (aid, hovered) => backend.hover(aid, hovered)
        onSettingsRequested: settingsWindow.open()
        onTalkPressed: desktop.talkPressed()
        onTalkReleased: desktop.talkReleased()
        onPillAnswered: (aid, confirmId, approved) => backend.answer(aid, confirmId, approved)
        onPillApproved: aid => backend.approve(aid)
        onPillCancelled: aid => backend.cancel(aid)
        onDismissed: popoverWindow.hide()

        // Clicks on the glass stay on the glass.
        MouseArea {
            z: -1
            anchors.fill: parent
        }
    }

    // Settings: the same glass as the popover, its own window. Its content
    // exists only while it is open, so a key typed in it is gone with it.
    Window {
        id: settingsWindow
        title: "Falling Fast Settings"
        visible: false
        color: "transparent"
        flags: Qt.Window | Qt.FramelessWindowHint
        property string blurKind: "TintOnly"
        readonly property real panelWidth: 560
        readonly property real panelHeight: Math.min(700, Math.max(420, Screen.desktopAvailableHeight - settingsTheme.shadowMargins[1] - settingsTheme.shadowMargins[3] - 40))
        width: panelWidth + settingsTheme.shadowMargins[0] + settingsTheme.shadowMargins[2]
        height: panelHeight + settingsTheme.shadowMargins[1] + settingsTheme.shadowMargins[3]

        function open() {
            popoverWindow.hide();
            desktop.activate(settingsWindow, "");
        }

        function applyBlur() {
            if (visible)
                blurKind = desktop.blur(settingsWindow, Qt.rect(settingsTheme.shadowMargins[0], settingsTheme.shadowMargins[1], panelWidth, panelHeight), settingsTheme.radius, settingsTheme.smoked);
        }

        onVisibleChanged: {
            if (visible) {
                applyBlur();
                backend.settingsOpened();
            } else {
                backend.settingsClosed();
            }
        }
        onHeightChanged: applyBlur()

        Loader {
            anchors.fill: parent
            active: settingsWindow.visible

            sourceComponent: SettingsWindow {
                x: settingsTheme.shadowMargins[0]
                y: settingsTheme.shadowMargins[1]
                width: settingsWindow.panelWidth
                height: settingsWindow.panelHeight
                focus: true
                theme: settingsTheme
                view: JSON.parse(backend.settingsView || "{}")
                onChanged: (field, value) => backend.settingsSet(field, value)
                onKeySaved: (kind, key) => backend.saveKey(kind, key)
                onKeyRemoved: kind => backend.removeKey(kind)
                onCopyRequested: kind => backend.copyText(kind)
                onTestRequested: backend.testPointer()
                onNewTokenRequested: backend.newMcpToken()
                onEngineInstallRequested: kind => backend.engineInstall(kind)
                onEngineCancelRequested: kind => backend.engineCancel(kind)
                onEngineRemoveRequested: kind => backend.engineRemove(kind)
                onLinkRequested: url => Qt.openUrlExternally(url)
                onCloseRequested: settingsWindow.hide()
                onMoveRequested: settingsWindow.startSystemMove()
            }
        }
    }

    // The apps to pick from (Background, Private), listed when asked.
    Platform.Menu {
        id: targetMenu
        property var apps: []

        function offer(json: string) {
            apps = JSON.parse(json || "[]");
            open(popover);
        }

        Instantiator {
            model: targetMenu.apps
            delegate: Platform.MenuItem {
                required property var modelData
                text: modelData.name
                onTriggered: backend.setTarget(modelData.pid, modelData.start, modelData.name)
            }
            onObjectAdded: (index, object) => targetMenu.insertItem(index, object as Platform.MenuItem)
            onObjectRemoved: (index, object) => targetMenu.removeItem(object as Platform.MenuItem)
        }

        Platform.MenuItem {
            enabled: false
            visible: targetMenu.apps.length === 0
            text: "No apps with a window"
        }
    }

    // Runs only while an extra assistant counts down to its automatic close.
    Timer {
        interval: Math.max(1, backend.nextCloseMs)
        running: backend.nextCloseMs >= 0
        repeat: true
        onTriggered: backend.tick()
    }

    Component.onCompleted: {
        // Windows: the popover stays out of Freefall's own screenshots too.
        host.prepare(popoverWindow, 2);
        host.prepare(settingsWindow, 2);
        backend.setScreens(overlay.screensJson, Qt.platform.pluginName);
        backend.start();
        desktop.startHotkeys();
    }

    Platform.SystemTrayIcon {
        visible: available
        icon.source: backend.listening ? "icons/tray-listening.svg" : "icons/tray.svg"
        tooltip: "Falling Fast"
        onActivated: reason => {
            if (reason === Platform.SystemTrayIcon.Trigger)
                popoverWindow.toggle("");
        }

        menu: Platform.Menu {
            Platform.MenuItem {
                text: "Open Falling Fast"
                onTriggered: popoverWindow.toggle("")
            }
            Platform.MenuItem {
                text: "Quit Falling Fast"
                onTriggered: Qt.quit()
            }
        }
    }
}
