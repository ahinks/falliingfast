// Follow system picks the look from the desktop's mode; a change of look
// restyles what is on screen at once.
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 520
    height: 760

    Theme {
        id: looks
    }

    Popover {
        id: popover
        theme: looks
        width: 360
    }

    TestCase {
        name: "Theme"
        when: windowShown

        function init() {
            looks.look = "FollowSystem";
            looks.systemDark = false;
        }

        function test_follow_system_picks_liquid_glass_in_light_and_smoked_glass_in_dark() {
            looks.systemDark = false;
            verify(!looks.smoked);
            compare(looks.name, "Liquid Glass");
            looks.systemDark = true;
            verify(looks.smoked);
            compare(looks.name, "Smoked glass");
        }

        function test_a_chosen_look_ignores_the_system() {
            looks.look = "LiquidGlass";
            looks.systemDark = true;
            compare(looks.name, "Liquid Glass");
            looks.look = "SmokedGlass";
            looks.systemDark = false;
            compare(looks.name, "Smoked glass");
        }

        function test_switching_the_look_applies_without_restart() {
            const glass = findChild(popover, "glass");
            const title = findChild(popover, "title");
            verify(glass && title);
            looks.look = "LiquidGlass";
            const lightTint = String(glass.tint);
            compare(title.color, looks.text);
            looks.look = "SmokedGlass";
            // The same objects, restyled.
            compare(findChild(popover, "glass"), glass);
            verify(String(glass.tint) !== lightTint);
            compare(glass.tint, looks.tint);
            compare(title.color, Qt.color("#f4f4f7"));
        }

        function test_smoked_glass_tokens_come_from_the_spec() {
            looks.look = "SmokedGlass";
            const t = looks.tint;
            verify(t.r * 255 >= 16 && t.r * 255 <= 28, t.r);
            verify(t.g * 255 >= 17 && t.g * 255 <= 29, t.g);
            verify(t.b * 255 >= 24 && t.b * 255 <= 38, t.b);
            verify(t.a >= 0.55 && t.a <= 0.6, t.a);
            verify(looks.rim.a >= 0.08 && looks.rim.a <= 0.14, looks.rim.a);
            compare(looks.shadowY, 24);
            compare(looks.shadowBlur, 60);
            fuzzyCompare(looks.shadow.a, 0.55, 0.005);
            compare(looks.text, Qt.color("#f4f4f7"));
            compare(looks.textSecondary, Qt.color("#b9bbc8"));
            compare(looks.accent, Qt.color("#a78bfa"));
        }

        function test_the_glass_is_clearer_with_blur_behind() {
            for (const look of ["LiquidGlass", "SmokedGlass"]) {
                looks.look = look;
                looks.blurBehind = false;
                const strong = looks.floor.a;
                looks.blurBehind = true;
                verify(looks.floor.a < strong, look + ": " + looks.floor.a + " under " + strong);
                compare(looks.floor, looks.floorWithBlur);
                looks.blurBehind = false;
                compare(looks.floor, looks.floorWithoutBlur);
            }
        }
    }
}
