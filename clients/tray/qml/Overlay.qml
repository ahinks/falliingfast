// The companion overlay: one click-through window per screen with the drops,
// their labels and bubbles, and the ink; and a small window for each confirm
// pill, the only part that takes input. The assistants' side (ui.rs) says
// what shows where (`view`); this only draws it.
//
// Windows show only while they have something to show: an empty overlay is
// hidden, not transparent. Main prepares each window for its platform
// (`windowCreated`: LayerShellQt on Wayland, capture exclusion on Windows)
// before it is first shown.
//
// The popover closes when an assistant starts acting, so the app's own
// windows stay out of the frames it sends (Linux cannot exclude them).
// Without an overlay layer (`available` false: Wayland without the layer
// shell) nothing shows here; the popover stays open and shows the drops'
// words and the pills itself.
pragma ComponentBehavior: Bound
import QtQuick

Item {
    id: overlay

    property Theme theme: Theme {}
    // {drops, pills, ink, acting} (ui.rs OverlayView).
    property var view: ({
            drops: [],
            pills: [],
            ink: [],
            acting: false
        })
    property bool available: true
    // Settings' countdown for the pill, in seconds.
    property real confirmSeconds: 10
    property Window popover: null
    property var screens: Application.screens
    property int lingerMs: 4000
    // Main's answers from the platform, asked when needed: the primary
    // screen's name, and whether an assistive technology is on (asked when
    // a pill appears and at each tick of its countdown).
    property var primaryName: () => ""
    property var assistiveCheck: () => false

    // Qt's screens for the assistants' side (ui.rs set_screens).
    readonly property string screensJson: {
        const list = [];
        const ask = primaryName;
        const primary = ask();
        for (let i = 0; i < screens.length; ++i) {
            const s = screens[i];
            list.push({
                x: s.virtualX,
                y: s.virtualY,
                w: s.width,
                h: s.height,
                ratio: s.devicePixelRatio,
                primary: s.name === primary
            });
        }
        return JSON.stringify(list);
    }

    readonly property bool acting: available && (view.acting || false)

    // A pill was answered; running out answers No.
    signal answered(int aid, string confirmId, bool approved)
    // kind 0: a screen's overlay, 1: a pill (OverlayHost.prepare).
    signal windowCreated(Window window, int kind)
    // A pill's place on its screen (OverlayHost.place, for Wayland).
    signal pillPlaced(Window window, int x, int y)
    // This pill window is to take the keyboard (OverlayHost.focus) with the
    // compositor's activation token, or "".
    signal pillFocusRequested(Window window, string token)

    readonly property bool pillShowing: available && pillModel.count > 0

    // A tap of push to talk while pills float: the lowest-numbered takes
    // the keyboard. False when no pill shows.
    function focusLowestPill(token: string): bool {
        let at = -1;
        let lowestAid = 0;
        for (let i = 0; i < pillWindows.count; ++i) {
            const w = pillWindows.objectAt(i) as PillWindow;
            if (w && w.visible && (at < 0 || w.aid < lowestAid)) {
                at = i;
                lowestAid = w.aid;
            }
        }
        if (at < 0)
            return false;
        const lowest = pillWindows.objectAt(at) as PillWindow;
        pillFocusRequested(lowest, token);
        lowest.takeKeys();
        return true;
    }

    function screenWindow(index: int): Window {
        return screenWindows.objectAt(index) as Window;
    }

    function pillWindow(confirmId: string): PillWindow {
        for (let i = 0; i < pillWindows.count; ++i) {
            const w = pillWindows.objectAt(i) as PillWindow;
            if (w && w.confirmId === confirmId)
                return w;
        }
        return null;
    }

    // Keeps a ListModel in step with `list` by `key`, so delegates (a drop in
    // flight, a pill counting down) live on while the view is published again.
    function sync(model: ListModel, list: var, key: string) {
        for (let i = model.count - 1; i >= 0; --i) {
            const k = model.get(i)[key];
            if (!list.some(e => e[key] === k))
                model.remove(i);
        }
        for (const entry of list) {
            let at = 0;
            while (at < model.count && model.get(at)[key] !== entry[key])
                ++at;
            if (at === model.count)
                model.append(entry);
            else
                model.set(at, entry);
        }
    }

    function syncPills() {
        sync(pillModel, available ? (view.pills || []).map(p => ({
                    aid: p.aid,
                    number: p.number,
                    numbered: p.numbered,
                    confirmId: p.confirm_id,
                    summary: p.summary,
                    countdown: p.countdown_s,
                    screenIndex: p.screen < overlay.screens.length ? p.screen : 0,
                    placed: p.x !== null && p.x !== undefined,
                    px: p.x || 0,
                    py: p.y || 0
                })) : [], "confirmId");
    }

    onActingChanged: if (acting && popover)
        popover.hide()
    onViewChanged: syncPills()
    onAvailableChanged: syncPills()

    ListModel {
        id: pillModel
    }

    Instantiator {
        id: screenWindows
        model: overlay.screens
        delegate: ScreenWindow {}
    }

    Instantiator {
        id: pillWindows
        model: pillModel
        delegate: PillWindow {}
    }

    // One screen's overlay: drops, labels, bubbles and ink. Takes no input.
    component ScreenWindow: Window {
        id: screenWindow

        required property var modelData
        required property int index

        readonly property var drops: (overlay.view.drops || []).filter(d => d.screen === index)
        readonly property var ink: (overlay.view.ink || []).filter(i => i.screen === index)
        readonly property bool anyDrop: {
            for (let i = 0; i < dropRepeater.count; ++i) {
                const d = dropRepeater.itemAt(i) as Drop;
                if (d && d.shown)
                    return true;
            }
            return false;
        }

        onDropsChanged: overlay.sync(dropModel, drops.map(d => ({
                        aid: d.aid,
                        number: d.number,
                        numbered: d.numbered,
                        placed: d.x !== null && d.x !== undefined,
                        px: d.x || 0,
                        py: d.y || 0,
                        motion: d.state,
                        busy: d.busy,
                        label: d.label,
                        say: d.say,
                        sayId: d.say_id || 0
                    })), "aid")

        screen: modelData
        x: modelData.virtualX
        y: modelData.virtualY
        width: modelData.width
        height: modelData.height
        color: "transparent"
        transientParent: null
        title: "Falling Fast overlay"
        flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint | Qt.WindowTransparentForInput | Qt.WindowDoesNotAcceptFocus | Qt.X11BypassWindowManagerHint
        // Never shown before Main has prepared it (a layer surface on
        // Wayland must be set up before its first show).
        property bool prepared: false
        visible: prepared && overlay.available && (ink.length > 0 || anyDrop)

        Component.onCompleted: {
            overlay.windowCreated(screenWindow, 0);
            prepared = true;
        }

        ListModel {
            id: dropModel
        }

        Repeater {
            model: screenWindow.ink

            Ink {
                required property var modelData
                required property int index
                objectName: "ink-" + modelData.aid + "-" + index
                theme: overlay.theme
                mark: modelData
            }
        }

        Repeater {
            id: dropRepeater
            model: dropModel

            Drop {
                required aid
                required number
                required numbered
                required motion
                required busy
                required label
                required say
                required sayId
                required property bool placed
                required property real px
                required property real py

                theme: overlay.theme
                lingerMs: overlay.lingerMs
                target: placed ? Qt.point(px, py) : null
                // At rest near the tray, side by side.
                home: Qt.point(screenWindow.width - 64 - 44 * aid, screenWindow.height - 96)
            }
        }
    }

    // One confirm pill in a window of its own, near its drop (or low in the
    // middle of the screen before the drop has a place).
    component PillWindow: Window {
        id: pillWindow

        required property int aid
        required property int number
        required property bool numbered
        required property string confirmId
        required property string summary
        required property real countdown
        required property int screenIndex
        required property bool placed
        required property real px
        required property real py

        readonly property var host: overlay.screens[pillWindow.screenIndex]
        // Room around the glass for its shadow rings.
        readonly property int pad: 22
        readonly property int localX: {
            const w = width, sw = host.width;
            const want = placed ? px - 40 : (sw - w) / 2;
            return Math.round(Math.max(0, Math.min(sw - w, want)));
        }
        readonly property int localY: {
            const h = height, sh = host.height;
            // Below the drop, or above it near the bottom edge. Pills
            // without a place stack upwards by assistant number; placed ones
            // step down a little by number, so two never cover each other.
            const step = (number - 1) * (placed ? 12 : h - 2 * pad + 10);
            const want = placed ? (py + 40 + h < sh ? py + 34 + step : py - h - 6 - step) : sh - h - 96 - step;
            return Math.round(Math.max(0, Math.min(sh - h, want)));
        }

        screen: host
        x: host.virtualX + localX
        y: host.virtualY + localY
        width: pill.width + 2 * pad
        height: pill.height + 2 * pad
        color: "transparent"
        transientParent: null
        title: "Falling Fast asks"
        flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint | Qt.WindowDoesNotAcceptFocus | Qt.X11BypassWindowManagerHint
        // Shown only once Main has prepared and placed it.
        property bool prepared: false
        visible: prepared && overlay.available

        function takeKeys() {
            pill.takeKeys();
        }

        onLocalXChanged: overlay.pillPlaced(pillWindow, localX, localY)
        onLocalYChanged: overlay.pillPlaced(pillWindow, localX, localY)
        Component.onCompleted: {
            overlay.windowCreated(pillWindow, 1);
            overlay.pillPlaced(pillWindow, localX, localY);
            prepared = true;
        }

        ConfirmPill {
            id: pill
            x: pillWindow.pad
            y: pillWindow.pad
            theme: overlay.theme
            summary: pillWindow.summary
            number: pillWindow.number
            numbered: pillWindow.numbered
            settingSeconds: overlay.confirmSeconds
            brainSeconds: pillWindow.countdown
            assistiveCheck: overlay.assistiveCheck
            onAnswered: approved => overlay.answered(pillWindow.aid, pillWindow.confirmId, approved)
        }
    }
}
