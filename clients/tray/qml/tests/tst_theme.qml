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
        id: theme
    }

    Popover {
        id: popover
        theme: theme
        width: 360
    }

    TestCase {
        name: "Theme"
        when: windowShown

        function init() {
            theme.look = "FollowSystem";
            theme.systemDark = false;
        }

        function test_follow_system_picks_liquid_glass_in_light_and_smoked_glass_in_dark() {
            theme.systemDark = false;
            verify(!theme.smoked);
            compare(theme.name, "Liquid Glass");
            theme.systemDark = true;
            verify(theme.smoked);
            compare(theme.name, "Smoked glass");
        }

        function test_a_chosen_look_ignores_the_system() {
            theme.look = "LiquidGlass";
            theme.systemDark = true;
            compare(theme.name, "Liquid Glass");
            theme.look = "SmokedGlass";
            theme.systemDark = false;
            compare(theme.name, "Smoked glass");
        }

        function test_switching_the_look_applies_without_restart() {
            const glass = findChild(popover, "glass");
            const title = findChild(popover, "title");
            verify(glass && title);
            theme.look = "LiquidGlass";
            const lightTint = String(glass.tint);
            compare(title.color, theme.text);
            theme.look = "SmokedGlass";
            // The same objects, restyled.
            compare(findChild(popover, "glass"), glass);
            verify(String(glass.tint) !== lightTint);
            compare(glass.tint, theme.tint);
            compare(title.color, Qt.color("#f4f4f7"));
        }

        function test_smoked_glass_tokens_come_from_the_spec() {
            theme.look = "SmokedGlass";
            const t = theme.tint;
            verify(t.r * 255 >= 16 && t.r * 255 <= 28, t.r);
            verify(t.g * 255 >= 17 && t.g * 255 <= 29, t.g);
            verify(t.b * 255 >= 24 && t.b * 255 <= 38, t.b);
            verify(t.a >= 0.55 && t.a <= 0.6, t.a);
            verify(theme.rim.a >= 0.08 && theme.rim.a <= 0.14, theme.rim.a);
            compare(theme.shadowY, 24);
            compare(theme.shadowBlur, 60);
            fuzzyCompare(theme.shadow.a, 0.55, 0.005);
            compare(theme.text, Qt.color("#f4f4f7"));
            compare(theme.textSecondary, Qt.color("#b9bbc8"));
            compare(theme.accent, Qt.color("#a78bfa"));
        }

        function test_the_glass_is_clearer_with_blur_behind() {
            for (const look of ["LiquidGlass", "SmokedGlass"]) {
                theme.look = look;
                theme.blurBehind = false;
                const strong = theme.floor.a;
                theme.blurBehind = true;
                verify(theme.floor.a < strong, look + ": " + theme.floor.a + " under " + strong);
                compare(theme.floor, theme.floorWithBlur);
                theme.blurBehind = false;
                compare(theme.floor, theme.floorWithoutBlur);
            }
        }
    }
}
