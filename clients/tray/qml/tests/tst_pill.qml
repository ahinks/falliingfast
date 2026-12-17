// The confirm pill: its countdown is the shorter of Settings and the brain's
// limit, hovering pauses it, and running out answers No.
pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 600
    height: 200

    Theme {
        id: looks
    }

    Component {
        id: pillComponent
        ConfirmPill {
            theme: looks
            x: 20
            y: 40
            summary: "Delete 12 files"
            number: 1
        }
    }

    TestCase {
        name: "ConfirmPill"
        when: windowShown

        function pill(setting, brain) {
            return createTemporaryObject(pillComponent, root, {
                settingSeconds: setting,
                brainSeconds: brain
            });
        }

        function test_countdown_is_min_of_setting_and_countdown_s() {
            compare(pill(10, 4).seconds, 4);
            compare(pill(3, 7).seconds, 3);
            compare(pill(10, 10).seconds, 10);
            // A broken setting (Settings clamps it too) is the default, still capped.
            compare(pill(NaN, 30).seconds, 10);
            compare(pill(-2, 6).seconds, 6);
            // The brain's limit wins even when it is 0: answered No at once.
            compare(pill(10, 0).seconds, 0);
            const p = pill(10, 4);
            compare(p.remaining, 4, "a new pill starts full");
            verify(findChild(p, "summary").text === "Delete 12 files");
        }

        function test_hover_pauses_the_countdown() {
            const p = pill(10, 2);
            const answered = createTemporaryObject(spyComponent, root, {
                target: p
            });
            tryVerify(() => p.remaining < 1.95, 1000, "counting down");
            mouseMove(p, p.width / 2, p.height / 2);
            tryVerify(() => p.hovered, 1000, "hovered");
            const held = p.remaining;
            wait(400);
            compare(p.remaining, held, "paused while hovered");
            mouseMove(root, 5, 5);
            tryVerify(() => !p.hovered, 1000, "left");
            tryVerify(() => p.remaining < held, 1000, "counting again");
            compare(answered.count, 0);
        }

        function test_expiry_answers_no() {
            const p = pill(10, 0.3);
            const answered = createTemporaryObject(spyComponent, root, {
                target: p
            });
            tryCompare(answered, "count", 1, 2000);
            compare(answered.signalArguments[0][0], false);
            compare(p.remaining, 0);
            wait(200);
            compare(answered.count, 1, "answered once");
        }

        function test_approve_and_cancel_answer_once() {
            const p = pill(10, 8);
            const answered = createTemporaryObject(spyComponent, root, {
                target: p
            });
            mouseClick(findChild(p, "approve"));
            compare(answered.count, 1);
            compare(answered.signalArguments[0][0], true);
            mouseClick(findChild(p, "cancel"));
            compare(answered.count, 1, "a pill is answered once");
            const q = pill(10, 8);
            const cancelled = createTemporaryObject(spyComponent, root, {
                target: q
            });
            mouseClick(findChild(q, "cancel"));
            compare(cancelled.signalArguments[0][0], false);
        }

        function test_a_long_question_wraps_and_is_never_cut_short() {
            const two = "Delete the 12 files in Downloads that are older than a year, including the two zip archives";
            const p = createTemporaryObject(pillComponent, root, {
                summary: two
            });
            const text = findChild(p, "summary");
            tryVerify(() => text.lineCount >= 2, 1000, "wraps");
            verify(!text.truncated, "all of it shows: " + text.lineCount + " lines, " + text.width + " wide");
            verify(p.height > 64, "the pill grows: " + p.height);
            verify(!findChild(p, "showAll").visible);

            const longest = two + ". " + two + ". " + two + ". " + two + ".";
            const q = createTemporaryObject(pillComponent, root, {
                summary: longest
            });
            const cut = findChild(q, "summary");
            tryVerify(() => cut.lineCount === 3 && cut.truncated, 1000, "three lines first");
            const showAll = findChild(q, "showAll");
            verify(showAll.visible, "a Show all for the rest");
            const before = q.height;
            mouseClick(showAll);
            tryVerify(() => !cut.truncated, 1000, "all of it after Show all");
            tryVerify(() => q.height > before + 40, 1000, "grown again: " + before);
            verify(!showAll.visible);
            verify(q.Accessible.name.indexOf(longest) >= 0, "screen readers get every word");
        }

        function test_with_assistive_tech_it_waits_for_the_answer() {
            const p = createTemporaryObject(pillComponent, root, {
                brainSeconds: 0.3,
                assistiveTech: true
            });
            const answered = createTemporaryObject(spyComponent, root, {
                target: p
            });
            wait(600);
            compare(answered.count, 0, "no expiry");
            compare(p.remaining, 0.3);
            verify(findChild(p, "asks").text.indexOf("Waiting for your answer") >= 0);
            verify(p.Accessible.description.indexOf("Waiting for your answer") === 0);
            mouseClick(findChild(p, "approve"));
            compare(answered.signalArguments[0][0], true);
        }

        function test_assistive_tech_turning_on_while_it_counts_pauses_it() {
            let on = false;
            const p = createTemporaryObject(pillComponent, root, {
                brainSeconds: 0.6,
                assistiveCheck: () => on
            });
            const answered = createTemporaryObject(spyComponent, root, {
                target: p
            });
            verify(!p.assistiveTech, "off when it appeared");
            tryVerify(() => p.remaining < 0.55, 1000, "counting down");
            on = true;
            tryVerify(() => p.assistiveTech, 500, "seen at the next tick");
            const held = p.remaining;
            wait(800);
            compare(answered.count, 0, "no expiry once a screen reader is on");
            compare(p.remaining, held, "the clock stopped");
            verify(findChild(p, "asks").text.indexOf("Waiting for your answer") >= 0);
        }

        function test_assistive_tech_already_on_is_seen_when_it_appears() {
            const p = createTemporaryObject(pillComponent, root, {
                brainSeconds: 0.3,
                assistiveCheck: () => true
            });
            verify(p.assistiveTech);
        }

        function test_an_expanded_question_scrolls_past_its_maximum_height() {
            const sentence = "Delete the 12 files in Downloads that are older than a year, including the two zip archives. ";
            const q = createTemporaryObject(pillComponent, root, {
                summary: sentence.repeat(16),
                maxSummaryHeight: 120
            });
            const view = findChild(q, "summaryView");
            mouseClick(findChild(q, "showAll"));
            const text = findChild(q, "summary");
            tryVerify(() => !text.truncated, 1000, "all of it");
            tryVerify(() => view.height === 120, 1000, "capped at its maximum: " + view.height);
            verify(view.contentHeight > view.height, "the rest scrolls");
            verify(view.interactive);
            verify(q.height < 120 + 80, "the pill stays on screen: " + q.height);
        }

        function test_stacked_buttons_sit_under_the_question() {
            const p = createTemporaryObject(pillComponent, root, {
                stacked: true,
                width: 320
            });
            const summary = findChild(p, "summary");
            const approve = findChild(p, "approve");
            const top = approve.mapToItem(p, 0, 0).y;
            verify(top > summary.mapToItem(p, 0, 0).y + summary.height - 1, "under the words");
        }

        function test_given_the_keyboard_enter_approves_tab_moves_and_esc_cancels() {
            const p = pill(30, 30);
            const approved = createTemporaryObject(spyComponent, root, {
                target: p
            });
            verify(!findChild(p, "approve").activeFocus, "never takes the keyboard by itself");
            p.takeKeys();
            verify(findChild(p, "approve").activeFocus);
            keyClick(Qt.Key_Return);
            compare(approved.count, 1);
            compare(approved.signalArguments[0][0], true, "Enter approves");

            const q = pill(30, 30);
            const moved = createTemporaryObject(spyComponent, root, {
                target: q
            });
            q.takeKeys();
            keyClick(Qt.Key_Tab);
            verify(findChild(q, "cancel").activeFocus, "Tab moves to Cancel");
            keyClick(Qt.Key_Tab);
            verify(findChild(q, "approve").activeFocus, "and back");
            keyClick(Qt.Key_Tab);
            keyClick(Qt.Key_Return);
            compare(moved.signalArguments[0][0], false, "Enter on Cancel cancels");

            const r = pill(30, 30);
            const cancelled = createTemporaryObject(spyComponent, root, {
                target: r
            });
            r.takeKeys();
            keyClick(Qt.Key_Escape);
            compare(cancelled.count, 1);
            compare(cancelled.signalArguments[0][0], false, "Esc cancels");
        }

        function test_screen_readers_hear_the_question() {
            const p = pill(10, 8);
            compare(p.Accessible.role, Accessible.AlertMessage);
            verify(p.Accessible.name.indexOf("Delete 12 files") >= 0);
            compare(findChild(p, "approve").Accessible.name, "Approve");
            compare(findChild(p, "cancel").Accessible.name, "Cancel");
        }
    }

    Component {
        id: spyComponent
        SignalSpy {
            signalName: "answered"
        }
    }
}
