// Drive's consent sheet: its copy names how to stop Drive on this desktop,
// and declining keeps Drive locked.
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

    ConsentSheet {
        id: sheet
        theme: looks
        width: 324
    }

    Popover {
        id: popover
        y: 300
        theme: looks
        width: 360
        mode: "dry-run"
    }

    SignalSpy {
        id: given
        target: popover
        signalName: "driveConsentGiven"
    }

    SignalSpy {
        id: lockedPicked
        target: popover
        signalName: "driveLockedPicked"
    }

    SignalSpy {
        id: picked
        target: popover
        signalName: "modePicked"
    }

    TestCase {
        name: "Consent"
        when: windowShown

        function init() {
            given.clear();
            lockedPicked.clear();
            picked.clear();
            popover.driveConsent = false;
            popover.drivePlatform = true;
            popover.consentAsked = false;
            popover.typingStopsDrive = true;
        }

        function text(item, name) {
            return findChild(item, name).text;
        }

        function test_copy_names_the_wayland_limits() {
            sheet.typingStopsDrive = false;
            const stop = text(sheet, "consent-stop");
            verify(stop.indexOf("Typing does not stop Drive") >= 0, stop);
            verify(stop.indexOf("Super+Esc") >= 0, stop);
            verify(stop.indexOf("move the mouse") >= 0, stop);
            verify(stop.indexOf("Esc twice") < 0, "Wayland hides Esc from apps: " + stop);
            verify(text(sheet, "consent-does").indexOf("moves your pointer and types") >= 0);
            verify(text(sheet, "consent-asks").indexOf("Risky steps still ask") >= 0);

            sheet.typingStopsDrive = true;
            const elsewhere = text(sheet, "consent-stop");
            verify(elsewhere.indexOf("type") >= 0 && elsewhere.indexOf("Esc twice") >= 0, elsewhere);
            verify(elsewhere.indexOf("does not stop") < 0, elsewhere);
            for (const name of ["consentTitle", "consent-does", "consent-stop", "consent-asks", "consent-revoke"])
                verify(text(sheet, name).indexOf("\u2014") < 0, "no em dash: " + name);
        }

        function test_picking_drive_before_consent_shows_the_sheet() {
            popover.typingStopsDrive = false;
            const drive = findChild(popover, "mode-drive");
            mouseClick(drive);
            verify(popover.consentAsked);
            const shown = findChild(popover, "consentSheet");
            verify(shown.visible);
            verify(text(shown, "consent-stop").indexOf("Super+Esc") >= 0, "the popover passes the desktop on");
            compare(picked.count, 0, "Drive is not picked yet");
            compare(lockedPicked.count, 0);
            mouseClick(findChild(shown, "consentAccept"));
            compare(given.count, 1);
            verify(!popover.consentAsked);
        }

        function test_declining_keeps_drive_locked() {
            mouseClick(findChild(popover, "mode-drive"));
            verify(popover.consentAsked);
            mouseClick(findChild(popover, "consentDecline"));
            verify(!popover.consentAsked);
            compare(given.count, 0);
            compare(picked.count, 0);
            compare(popover.mode, "dry-run");
            verify(findChild(popover, "mode-drive").locked, "still locked");
            // Esc declines too.
            mouseClick(findChild(popover, "mode-drive"));
            verify(popover.consentAsked);
            keyClick(Qt.Key_Escape);
            verify(!popover.consentAsked);
            compare(given.count, 0);
        }

        function test_hiding_the_popover_closes_the_sheet() {
            mouseClick(findChild(popover, "mode-drive"));
            verify(popover.consentAsked);
            popover.visible = false;
            verify(!popover.consentAsked);
            popover.visible = true;
            verify(!findChild(popover, "consentSheet").visible);
            compare(given.count, 0);
        }

        function test_no_sheet_where_drive_is_locked_on_this_desktop() {
            popover.drivePlatform = false;
            mouseClick(findChild(popover, "mode-drive"));
            verify(!popover.consentAsked);
            compare(lockedPicked.count, 1, "the popover says why instead");
        }
    }
}
