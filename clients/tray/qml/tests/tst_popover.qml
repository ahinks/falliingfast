// The popover: the task field, refusals, the target picker, the cards, and
// the companion when it cannot float.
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

    Popover {
        id: popover
        theme: looks
        width: 360
    }

    SignalSpy {
        id: submitted
        target: popover
        signalName: "submitted"
    }

    SignalSpy {
        id: stopped
        target: popover
        signalName: "stopRequested"
    }

    SignalSpy {
        id: closed
        target: popover
        signalName: "closeRequested"
    }

    SignalSpy {
        id: pillAnswered
        target: popover
        signalName: "pillAnswered"
    }

    SignalSpy {
        id: pillApproved
        target: popover
        signalName: "pillApproved"
    }

    SignalSpy {
        id: pillCancelled
        target: popover
        signalName: "pillCancelled"
    }

    SignalSpy {
        id: dismissed
        target: popover
        signalName: "dismissed"
    }

    function card(aid, status, queued) {
        return {
            aid: aid,
            number: aid + 1,
            title: "Task " + (aid + 1),
            status: status,
            tone: "running",
            detail: "",
            queued: queued,
            busy: true,
            closable: aid > 0,
            instant: false
        };
    }

    TestCase {
        name: "Popover"
        when: windowShown

        function init() {
            submitted.clear();
            stopped.clear();
            closed.clear();
            popover.cards = [];
            popover.refusal = "";
            popover.mode = "dry-run";
            popover.privateMode = false;
            looks.reduceMotion = false;
            popover.listening = false;
            popover.companionInside = false;
            popover.drops = [];
            popover.pills = [];
            pillAnswered.clear();
            pillApproved.clear();
            pillCancelled.clear();
            dismissed.clear();
            findChild(popover, "field").text = "";
            // Cards removed above go at the next turn of the event loop.
            wait(0);
        }

        function test_a_card_marks_a_request_that_ran_without_a_model() {
            const plain = root.card(0, "Done", 0);
            const quick = root.card(1, "Done", 0);
            quick.instant = true;
            popover.cards = [plain, quick];
            wait(0);
            verify(!findChild(popover, "instant-0").visible);
            verify(findChild(popover, "instant-1").visible, "Instant badge");
        }

        function test_a_card_says_sent_or_not_checked_when_nothing_proved_it_worked() {
            const checked = root.card(0, "Done", 0);
            checked.tone = "done";
            const sent = root.card(1, "Sent", 0);
            sent.tone = "done";
            const unknown = root.card(2, "Not checked", 0);
            unknown.tone = "idle";
            popover.cards = [checked, sent, unknown];
            wait(0);
            compare(findChild(popover, "status-0").text, "Done");
            compare(findChild(popover, "status-1").text, "Sent");
            compare(findChild(popover, "status-2").text, "Not checked");
            compare(findChild(popover, "dot-1").color, looks.toneColor("done"));
            compare(findChild(popover, "dot-2").color, looks.toneColor("idle"), "no done colour without a reading");
        }

        function test_placeholder_is_ask_freefall_anything() {
            const placeholder = findChild(popover, "placeholder");
            compare(placeholder.text, "Ask Falling Fast anything");
            verify(placeholder.visible);
            const field = findChild(popover, "field");
            field.forceActiveFocus();
            keyClick(Qt.Key_O);
            verify(!placeholder.visible);
        }

        function test_enter_sends_the_request_and_clears_the_field() {
            const field = findChild(popover, "field");
            field.forceActiveFocus();
            field.text = "open files";
            keyClick(Qt.Key_Return);
            compare(submitted.count, 1);
            compare(submitted.signalArguments[0][0], "open files");
            compare(field.text, "");
            keyClick(Qt.Key_Return);
            compare(submitted.count, 1, "an empty field sends nothing");
        }

        function test_three_cards_max_with_queue_counts() {
            popover.cards = [root.card(0, "Working", 2), root.card(1, "Working", 3), root.card(2, "Working", 0), root.card(3, "Working", 1)];
            const cards = findChild(popover, "cards");
            compare(cards.count, 3);
            compare(findChild(popover, "queued-0").text, "2 waiting");
            compare(findChild(popover, "queued-1").text, "3 waiting");
            verify(!findChild(popover, "queued-2").visible, "nothing waiting, nothing shown");
            compare(findChild(popover, "queued-3"), null);
        }

        function test_cards_keep_their_place_when_one_closes() {
            popover.cards = [root.card(0, "Working", 0), root.card(1, "Done", 0), root.card(2, "Working", 0)];
            const third = findChild(popover, "card-2");
            popover.cards = [root.card(0, "Working", 0), root.card(2, "Working", 0)];
            compare(findChild(popover, "cards").count, 2);
            compare(findChild(popover, "card-2"), third, "the same card, not a new one");
            compare(findChild(popover, "card-1"), null);
        }

        function test_refusal_copy_appears() {
            const refusal = findChild(popover, "refusal");
            verify(!refusal.visible);
            popover.refusal = "Already 3 requests waiting. Wait or say stop.";
            verify(refusal.visible);
            compare(refusal.text, "Already 3 requests waiting. Wait or say stop.");
            popover.refusal = "Three assistants are already working. Wait for one to finish or stop one.";
            compare(refusal.text, "Three assistants are already working. Wait for one to finish or stop one.");
        }

        function test_every_card_shows_brain_disconnected() {
            const gone = [root.card(0, "Brain disconnected", 0), root.card(1, "Brain disconnected", 0)];
            gone[0].tone = gone[1].tone = "disconnected";
            popover.cards = gone;
            compare(findChild(popover, "status-0").text, "Brain disconnected");
            compare(findChild(popover, "status-1").text, "Brain disconnected");
        }

        function test_stop_and_close_name_their_card() {
            popover.cards = [root.card(0, "Working", 0), root.card(1, "Working", 0)];
            // Laid out (until then both cards sit at the top, one over the other).
            waitForRendering(popover);
            verify(!findChild(popover, "close-0").visible, "the first assistant has no close");
            mouseClick(findChild(popover, "stop-1"));
            compare(stopped.count, 1);
            compare(stopped.signalArguments[0][0], 1);
            mouseClick(findChild(popover, "close-1"));
            compare(closed.count, 1);
            compare(closed.signalArguments[0][0], 1);
        }

        function test_target_picker_for_background_and_private() {
            const picker = findChild(popover, "targetPicker");
            popover.mode = "dry-run";
            verify(!picker.visible);
            popover.mode = "background";
            verify(picker.visible);
            popover.mode = "guide";
            verify(!picker.visible);
            popover.privateMode = true;
            verify(picker.visible);
        }

        function test_reduce_motion_stops_the_sheen_and_breathing() {
            popover.cards = [root.card(0, "Waiting for you", 0)];
            const glass = findChild(popover, "glass");
            const dot = findChild(popover, "dot-0");
            verify(glass.animated);
            verify(dot.breathing);
            looks.reduceMotion = true;
            verify(!glass.animated);
            verify(!dot.breathing);
        }

        function test_no_layer_shell_moves_the_companion_into_the_popover() {
            const companion = findChild(popover, "companion");
            popover.companionNote = "Floating companion unavailable on this desktop";
            popover.drops = [{
                    aid: 0,
                    number: 1,
                    numbered: false,
                    say: "Opening Files",
                    label: ""
                }];
            popover.pills = [{
                    aid: 0,
                    number: 1,
                    numbered: false,
                    confirm_id: "c1",
                    summary: "Delete 12 files",
                    countdown_s: 30
                }];
            verify(!companion.visible, "it floats: nothing here");
            verify(findChild(popover, "pill-0") === null);

            popover.companionInside = true;
            verify(companion.visible);
            compare(findChild(popover, "companionNote").text, "Floating companion unavailable on this desktop");
            tryVerify(() => findChild(popover, "companionLine-0") !== null, 1000, "the drop's words");
            const pill = findChild(popover, "pill-0");
            verify(pill !== null, "the pill");
            compare(findChild(pill, "summary").text, "Delete 12 files");
            mouseClick(findChild(pill, "approve"));
            compare(pillAnswered.count, 1);
            compare(pillAnswered.signalArguments[0][0], 0);
            compare(pillAnswered.signalArguments[0][1], "c1");
            compare(pillAnswered.signalArguments[0][2], true);
        }

        function test_listening_shows_on_the_mic_and_in_the_field() {
            compare(findChild(popover, "mic").Accessible.name, "Hold to talk");
            popover.listening = true;
            compare(findChild(popover, "placeholder").text, "Listening");
            compare(findChild(popover, "mic").Accessible.name, "Listening");
        }

        function test_the_header_says_listening_in_the_accent_while_the_microphone_is_open() {
            popover.headline = "Ready";
            compare(findChild(popover, "headline").text, "Ready");
            popover.listening = true;
            compare(findChild(popover, "headline").text, "Listening");
            compare(findChild(popover, "headline").color, popover.theme.accent);
            popover.listening = false;
            compare(findChild(popover, "headline").text, "Ready");
            verify(findChild(popover, "headline").color !== popover.theme.accent);
        }

        function test_the_keyboard_answers_the_lowest_numbered_pill() {
            const asking = (aid, id) => ({
                    aid: aid,
                    number: aid + 1,
                    numbered: true,
                    confirm_id: id,
                    summary: "Delete 12 files",
                    countdown_s: 30
                });
            const field = findChild(popover, "field");
            field.forceActiveFocus();
            field.text = "open files";
            keyClick(Qt.Key_Escape);
            compare(dismissed.count, 1, "nothing asks: Esc closes");
            compare(pillCancelled.count, 0);

            popover.pills = [asking(2, "c2"), asking(1, "c1")];
            compare(popover.lowestAskingAid, 1);
            keyClick(Qt.Key_Return, Qt.ControlModifier);
            compare(pillApproved.count, 1, "Ctrl+Enter approves");
            compare(pillApproved.signalArguments[0][0], 1, "the lowest-numbered");
            compare(submitted.count, 0, "and sends nothing");
            compare(field.text, "open files");
            keyClick(Qt.Key_Escape);
            compare(pillCancelled.count, 1, "Esc cancels");
            compare(pillCancelled.signalArguments[0][0], 1);
            compare(dismissed.count, 1);
            keyClick(Qt.Key_Return);
            compare(submitted.count, 1, "Enter alone still sends");
        }

        function test_unbound_global_keys_are_said_under_the_header() {
            const note = findChild(popover, "keysProblem");
            verify(!note.visible);
            popover.keysProblem = "Ctrl+Space and Super+Esc are not available on this desktop.";
            verify(note.visible);
            compare(note.text, "Ctrl+Space and Super+Esc are not available on this desktop.");
            popover.keysProblem = "";
        }
    }
}
