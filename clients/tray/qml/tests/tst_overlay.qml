// The overlay: the popover closes while an assistant acts, ink stays after
// its task until the assistants' side clears it, an empty overlay hides its
// windows, and a window is prepared before it is first shown.
pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 400
    height: 300

    Theme {
        id: looks
    }

    Window {
        id: popoverWindow
        width: 100
        height: 100
    }

    Overlay {
        id: overlay
        theme: looks
        popover: popoverWindow
        lingerMs: 200
    }

    SignalSpy {
        id: answered
        target: overlay
        signalName: "answered"
    }

    // Whether each window was already on screen when Main got to prepare it.
    property var shownWhenPrepared: []
    Connections {
        target: overlay
        function onWindowCreated(window: Window, kind: int) {
            root.shownWhenPrepared.push(window.visible);
        }
    }

    function pill(aid, confirmId) {
        return {
            aid: aid,
            number: aid + 1,
            numbered: true,
            confirm_id: confirmId,
            summary: "Delete 12 files",
            countdown_s: 30,
            screen: 0,
            x: null,
            y: null
        };
    }

    function view(acting, ink, busy) {
        return {
            drops: [{
                    aid: 0,
                    number: 1,
                    numbered: false,
                    screen: 0,
                    x: 120,
                    y: 140,
                    state: busy ? "working" : "done",
                    busy: busy,
                    label: "",
                    say: ""
                }],
            pills: [],
            ink: ink,
            acting: acting
        };
    }

    readonly property var circle: ({
            aid: 0,
            kind: "circle",
            screen: 0,
            x: 200,
            y: 150,
            w: 0,
            h: 0,
            x2: 0,
            y2: 0,
            r: 30
        })

    TestCase {
        name: "Overlay"
        when: windowShown

        function init() {
            overlay.available = true;
            overlay.view = {
                drops: [],
                pills: [],
                ink: [],
                acting: false
            };
            answered.clear();
        }

        function test_popover_closes_while_an_assistant_acts() {
            popoverWindow.show();
            tryVerify(() => popoverWindow.visible);
            overlay.view = root.view(true, [], true);
            verify(!popoverWindow.visible, "closed when a task starts acting");
            // Reopened while the task runs: it stays open until the next one.
            popoverWindow.show();
            overlay.view = root.view(true, [root.circle], true);
            verify(popoverWindow.visible);
            popoverWindow.hide();

            // Without an overlay layer (Task 12's fallback) the popover shows
            // the work, so it stays open.
            overlay.view = root.view(false, [], false);
            overlay.available = false;
            popoverWindow.show();
            overlay.view = root.view(true, [], true);
            verify(popoverWindow.visible);
            popoverWindow.hide();
        }

        function test_ink_stays_after_the_task_until_it_is_cleared() {
            overlay.view = root.view(true, [root.circle], true);
            const win = overlay.screenWindow(0);
            tryVerify(() => win.visible, 1000, "shown with ink");
            verify(findChild(win.contentItem, "ink-0-0"), "the circle is drawn");
            // The task ended; its ink is still sent, to be read.
            overlay.view = root.view(false, [root.circle], false);
            wait(400);
            verify(win.visible, "still shown for the ink after the drop's linger");
            verify(findChild(win.contentItem, "ink-0-0"), "the circle stays");
            // The next request, a clear or its time: no ink is sent any more.
            overlay.view = root.view(false, [], false);
            tryVerify(() => findChild(win.contentItem, "ink-0-0") === null, 1000, "ink cleared");
            tryVerify(() => !win.visible, 2000, "an empty overlay is hidden, not transparent");
        }

        function test_windows_are_prepared_before_they_show() {
            root.shownWhenPrepared = [];
            overlay.view = {
                drops: [],
                pills: [root.pill(0, "k5")],
                ink: [],
                acting: false
            };
            const pw = overlay.pillWindow("k5");
            tryVerify(() => pw && pw.visible, 1000);
            compare(root.shownWhenPrepared, [false], "prepared while still hidden");
        }

        function test_pills_without_a_place_stack_by_assistant_number() {
            overlay.view = {
                drops: [],
                pills: [root.pill(0, "a"), root.pill(1, "b"), root.pill(2, "c")],
                ink: [],
                acting: false
            };
            const ys = ["a", "b", "c"].map(id => overlay.pillWindow(id).localY);
            verify(ys[1] < ys[0] && ys[2] < ys[1], "stacked upwards: " + ys);
            const a = overlay.pillWindow("a"), b = overlay.pillWindow("b");
            verify(b.localY + b.height - 2 * b.pad <= a.localY + a.pad, "no overlap: " + ys);
        }

        function test_a_pill_window_answers_for_its_assistant() {
            overlay.view = {
                drops: [],
                pills: [{
                        aid: 1,
                        number: 2,
                        numbered: true,
                        confirm_id: "k1",
                        summary: "Delete 12 files",
                        countdown_s: 0.3,
                        screen: 0,
                        x: null,
                        y: null
                    }],
                ink: [],
                acting: false
            };
            const pw = overlay.pillWindow("k1");
            verify(pw, "a window for the pill");
            tryVerify(() => pw.visible, 1000);
            tryCompare(answered, "count", 1, 2000);
            compare(answered.signalArguments[0][0], 1);
            compare(answered.signalArguments[0][1], "k1");
            compare(answered.signalArguments[0][2], false);
        }

        function test_a_tap_hands_the_keyboard_to_the_lowest_numbered_pill() {
            overlay.view = {
                drops: [],
                pills: [],
                ink: [],
                acting: false
            };
            verify(!overlay.pillShowing);
            verify(!overlay.focusLowestPill(""), "no pill: the tap opens the popover");
            const asks = []
            const record = (window, token) => asks.push([window, token]);
            overlay.pillFocusRequested.connect(record);
            overlay.view = {
                drops: [],
                pills: [root.pill(2, "k2"), root.pill(1, "k1")],
                ink: [],
                acting: false
            };
            const lowest = overlay.pillWindow("k1");
            tryVerify(() => lowest.visible && overlay.pillWindow("k2").visible, 1000);
            verify(overlay.pillShowing);
            verify(overlay.focusLowestPill("tok"));
            compare(asks.length, 1);
            verify(asks[0][0] === lowest, "the lowest-numbered pill's window");
            compare(asks[0][1], "tok");
            verify(findChild(lowest.contentItem, "approve").focus, "Approve has the focus");
            overlay.pillFocusRequested.disconnect(record);
        }
    }
}
