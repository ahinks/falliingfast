// The overlay: the popover closes while an assistant acts, ink clears when
// its task ends, and an empty overlay hides its windows.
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
        id: popover
        width: 100
        height: 100
    }

    Overlay {
        id: overlay
        theme: looks
        popover: popover
        lingerMs: 200
    }

    SignalSpy {
        id: answered
        target: overlay
        signalName: "answered"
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
            popover.show();
            tryVerify(() => popover.visible);
            overlay.view = root.view(true, [], true);
            verify(!popover.visible, "closed when a task starts acting");
            // Reopened while the task runs: it stays open until the next one.
            popover.show();
            overlay.view = root.view(true, [root.circle], true);
            verify(popover.visible);
            popover.hide();

            // Without an overlay layer (Task 12's fallback) the popover shows
            // the work, so it stays open.
            overlay.view = root.view(false, [], false);
            overlay.available = false;
            popover.show();
            overlay.view = root.view(true, [], true);
            verify(popover.visible);
            popover.hide();
        }

        function test_ink_clears_when_the_task_ends() {
            overlay.view = root.view(true, [root.circle], true);
            const win = overlay.screenWindow(0);
            tryVerify(() => win.visible, 1000, "shown with ink");
            verify(findChild(win.contentItem, "ink-0-0"), "the circle is drawn");
            // The task ended: the assistants' side sends no ink for it.
            overlay.view = root.view(false, [], false);
            tryVerify(() => findChild(win.contentItem, "ink-0-0") === null, 1000, "ink cleared");
            // The drop lingers a moment in its last state, then the window hides.
            verify(win.visible, "the drop lingers");
            tryVerify(() => !win.visible, 2000, "an empty overlay is hidden, not transparent");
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
    }
}
