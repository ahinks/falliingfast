// The companion drop: Airglide's motion states on Freefall's drop, the
// Mac app's flight, and one numbered drop per assistant.
pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 800
    height: 600

    Theme {
        id: looks
    }

    Component {
        id: dropComponent
        Drop {
            theme: looks
            aid: 0
            number: 1
            busy: true
            home: Qt.point(700, 500)
        }
    }

    Overlay {
        id: overlay
        theme: looks
    }

    function drop(aid) {
        return {
            aid: aid,
            number: aid + 1,
            numbered: true,
            screen: 0,
            x: 100 + 150 * aid,
            y: 200,
            state: "working",
            busy: true,
            label: "",
            say: ""
        };
    }

    TestCase {
        name: "Drop"
        when: windowShown

        function init() {
            looks.reduceMotion = false;
        }

        function test_motion_states() {
            const d = createTemporaryObject(dropComponent, root, {
                motion: "working"
            });
            const peak = Math.PI / 2;
            compare(d.wave("working", peak), 1);
            // Waiting for approval breathes calmly, at Airglide's 0.45.
            fuzzyCompare(d.wave("review", peak), 0.45, 1e-9);
            // Retrying hesitates: the same point of the breath is deeper one
            // cycle and shallower the next.
            const one = Math.abs(d.wave("retrying", peak));
            const two = Math.abs(d.wave("retrying", peak + 2 * Math.PI));
            verify(Math.abs(one - two) > 0.3, one + " vs " + two);
            // Error is still.
            compare(d.wave("error", peak), 0);
            compare(d.wave("done", peak), 0);

            verify(d.moving, "working moves");
            d.motion = "review";
            verify(d.moving, "review breathes");
            d.motion = "error";
            verify(!d.moving, "error is still");
            compare(d.breath, 0);
            verify(!findChild(d, "pulse").visible);

            d.motion = "working";
            verify(findChild(d, "pulse").visible, "a pulse ring while working");
            looks.reduceMotion = true;
            verify(!d.moving, "reduce motion stops all");
            compare(d.breath, 0);
            verify(!findChild(d, "pulse").visible);
        }

        function test_saying_the_same_again_shows_the_bubble_again() {
            const d = createTemporaryObject(dropComponent, root, {
                target: Qt.point(100, 100),
                say: "Done.",
                sayId: 1
            });
            const bubble = findChild(d, "bubble");
            verify(bubble.showing);
            bubble.showing = false;
            d.sayId = 2;
            verify(bubble.showing, "the same words, said again, show again");
        }

        function test_a_long_outage_stops_the_hesitating() {
            const d = createTemporaryObject(dropComponent, root, {
                motion: "retrying",
                retryMotionMs: 200
            });
            verify(d.moving, "hesitates at first");
            tryVerify(() => !d.moving, 1000, "then stays still");
            compare(d.breath, 0);
            d.motion = "working";
            verify(d.moving);
            d.motion = "retrying";
            verify(d.moving, "a new outage hesitates again");
        }

        function test_flight_arcs_up_the_screen_and_lands() {
            const d = createTemporaryObject(dropComponent, root, {
                target: Qt.point(100, 300)
            });
            const f = d.plan(Qt.point(100, 300), Qt.point(500, 300));
            verify(f.control.y < 300, "the arc goes up the screen");
            compare(d.ease(0), 0);
            compare(d.ease(1), 1);
            compare(d.ease(0.5), 0.5);
            const mid = d.along(f, 0.5);
            verify(mid.y < 300 && mid.x > 100 && mid.x < 500);
            verify(f.duration >= 550 && f.duration <= 1200);

            d.target = Qt.point(500, 300);
            verify(d.flying, "flies to a new target");
            tryVerify(() => !d.flying, 2000, "lands");
            compare(d.tip, Qt.point(500, 300));

            looks.reduceMotion = true;
            d.target = Qt.point(200, 100);
            verify(!d.flying, "reduce motion jumps");
            compare(d.tip, Qt.point(200, 100));
        }

        function test_each_assistant_has_its_own_numbered_drop() {
            overlay.view = {
                drops: [root.drop(0), root.drop(1), root.drop(2)],
                pills: [],
                ink: [],
                acting: false
            };
            const content = overlay.screenWindow(0).contentItem;
            for (let aid = 0; aid < 3; ++aid) {
                const d = findChild(content, "drop-" + aid);
                verify(d, "drop " + aid);
                verify(d.visible);
                const badge = findChild(d, "badge");
                verify(badge.visible);
                compare(findChild(d, "badgeText").text, String(aid + 1));
            }
            const one = root.drop(0);
            one.numbered = false;
            overlay.view = {
                drops: [one],
                pills: [],
                ink: [],
                acting: false
            };
            const only = findChild(content, "drop-0");
            verify(!findChild(only, "badge").visible, "one assistant: no number");
            tryVerify(() => findChild(content, "drop-1") === null, 1000, "the others' drops go");
        }
    }
}
