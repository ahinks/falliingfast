// The Activity view: rows show what each request used, with its badges;
// Clear and Back are signals. The words come from activity.rs.
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 520
    height: 900

    Theme {
        id: looks
    }

    function rows() {
        return [
            {
                title: "Open the downloads folder",
                state: "done",
                outcome: "Sent",
                time: "140 ms",
                calls: "No model",
                tokens: "",
                scope: "",
                cost: "",
                badges: ["Instant"]
            },
            {
                title: "Find the invoice",
                state: "done",
                time: "8.2 s",
                calls: "4 model calls",
                tokens: "at least 5,200 tokens in, 310 out",
                scope: "Main model + pointer",
                cost: "at least $0.0042",
                badges: ["Local pointer"],
                modality: "Voice",
                kinds: [
                    {
                        name: "Main model",
                        text: "3 calls \u00b7 5,000 tokens in (4,000 cached), 300 out"
                    },
                    {
                        name: "Speech to text",
                        text: "1 call \u00b7 2.4 s of audio"
                    }
                ]
            },
            {
                title: "Empty the trash",
                state: "done",
                time: "3.1 s",
                calls: "2 model calls",
                tokens: "1,200 tokens in, 80 out",
                scope: "Main model",
                cost: "",
                badges: ["Dexter"]
            }
        ];
    }

    Popover {
        id: popover
        theme: looks
        width: 360
        height: implicitHeight
    }

    SignalSpy {
        id: cleared
        target: popover
        signalName: "activityCleared"
    }

    TestCase {
        name: "Activity"
        when: windowShown

        function init() {
            popover.activity = root.rows();
            popover.activityShown = false;
            cleared.clear();
        }

        function child(name) {
            const item = findChild(popover, name);
            verify(item !== null, name + " exists");
            return item;
        }

        function test_rows_show_tokens_and_badges() {
            mouseClick(child("activityOpen"));
            verify(popover.activityShown);
            verify(child("activityView").visible);
            verify(!child("activityEmpty").visible);
            const list = child("activityList");
            tryCompare(list, "count", 3);
            tryVerify(() => findChild(list, "activityRow-2") !== null, 2000, "every row is laid out");

            const instant = findChild(list, "activityRow-0");
            verify(instant !== null);
            compare(findChild(instant, "activityRowTitle").text, "Open the downloads folder");
            verify(findChild(instant, "activityBadge-Instant") !== null, "Instant badge");
            compare(findChild(instant, "activityRowDetails").text, "Sent \u00b7 140 ms \u00b7 No model", "sent, not checked: never Done");
            verify(!findChild(instant, "activityRowScope").visible, "no totals, nothing counted");

            const counted = findChild(list, "activityRow-1");
            const details = findChild(counted, "activityRowDetails").text;
            verify(details.indexOf("at least 5,200 tokens in, 310 out") >= 0, details);
            verify(details.indexOf("at least $0.0042") >= 0, details);
            compare(findChild(counted, "activityRowScope").text, "Counts: Main model + pointer");
            verify(findChild(counted, "activityBadge-Local pointer") !== null);

            compare(findChild(counted, "activityModality").text, "Voice");
            verify(!findChild(instant, "activityModality").visible, "no modality, no label");
            // Opened, it shows each kind's numbers.
            const toggle = findChild(counted, "activityRowToggle");
            verify(toggle.visible);
            compare(toggle.text, "Show by kind");
            mouseClick(counted);
            compare(counted.expanded, true);
            compare(toggle.text, "Hide by kind");
            tryVerify(() => findChild(counted, "activityKind") !== null);
            verify(findChild(counted, "activityKind").text.indexOf("Main model: 3 calls") === 0);
            verify(!findChild(instant, "activityRowToggle").visible, "nothing to open");

            const dexter = findChild(list, "activityRow-2");
            verify(findChild(dexter, "activityBadge-Dexter") !== null);
            verify(findChild(dexter, "activityRowDetails").text.indexOf("$") < 0, "no cost unless reported");
        }

        function test_clear_and_back() {
            popover.activityShown = true;
            mouseClick(child("activityClear"));
            compare(cleared.count, 1);
            popover.activity = [];
            verify(child("activityEmpty").visible);
            verify(!child("activityClear").enabled, "nothing to clear");
            mouseClick(child("activityBack"));
            verify(!popover.activityShown);
            verify(child("activityOpen").visible, "the popover is back");
        }

        function test_escape_closes_the_view_first() {
            popover.activityShown = true;
            popover.forceActiveFocus();
            keyClick(Qt.Key_Escape);
            verify(!popover.activityShown);
        }
    }
}
