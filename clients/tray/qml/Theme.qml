// The two looks as tokens. Every glass piece reads its colours, rim, shadow
// and motion from one Theme, so switching the look restyles everything at
// once, without a restart.
//
// Liquid Glass (mockup A): clear frosted glass, bright rim, slow sheen.
// Smoked glass (mockup C): dark tint, hairline rim, deep shadow.
// Both share one violet identity: a deep purple accent, drop and ink.
// Values from the mockups and the spec's token table. The readability floor
// is the one addition: the least extra shade under the text that keeps every
// text run at 4.5:1 over a white or a black wallpaper, with or without blur
// (scripts/contrast.py checks it on every test run).
import QtQuick

QtObject {
    // Settings' Look: "FollowSystem", "LiquidGlass" or "SmokedGlass".
    property string look: "FollowSystem"
    // The desktop is in dark mode (Follow system picks Smoked glass then).
    property bool systemDark: false
    // The system asks for less motion: no sheen, no breathing, short fades.
    property bool reduceMotion: false

    readonly property bool smoked: look === "SmokedGlass" || (look === "FollowSystem" && systemDark)
    readonly property string name: smoked ? "Smoked glass" : "Liquid Glass"

    // Glass
    readonly property real radius: smoked ? 26 : 28
    readonly property color tint: smoked ? Qt.rgba(24 / 255, 25 / 255, 33 / 255, 0.58) : Qt.rgba(1, 1, 1, 0.30)
    // The compositor blurs what is behind the window (KWin or Acrylic, set
    // by the platform). The floor is then lighter, the owner's "clearer
    // when blur is on": the least that keeps every text run at 4.5:1 over
    // the blurred backgrounds with the sheen at its peak
    // (scripts/contrast.py --blur).
    property bool blurBehind: false
    readonly property color floorWithoutBlur: smoked ? Qt.rgba(14 / 255, 15 / 255, 20 / 255, 0.56) : Qt.rgba(1, 1, 1, 0.56)
    // Measured over tests/backgrounds/*-blurred.png (a 6 px Gaussian, about
    // KWin's default): 0.49 is Liquid's least (4.60:1; 0.48 gives 4.49),
    // 0.54 Smoked's (4.52:1 at the sheen's peak; 0.53 gives 4.40).
    readonly property color floorWithBlur: smoked ? Qt.rgba(14 / 255, 15 / 255, 20 / 255, 0.54) : Qt.rgba(1, 1, 1, 0.49)
    readonly property color floor: blurBehind ? floorWithBlur : floorWithoutBlur
    readonly property color rim: smoked ? Qt.rgba(1, 1, 1, 0.13) : Qt.rgba(1, 1, 1, 0.70)
    // The rim is brighter at the top, where the light comes from.
    readonly property color rimTop: smoked ? Qt.rgba(1, 1, 1, 0.24) : Qt.rgba(1, 1, 1, 0.98)
    // The drop shadow, drawn ahead of time by scripts/shadows.py from these
    // values (re-run it after a change; it prints the margins and slices).
    // Margins: the room it takes around the glass; slices: its nine-slice
    // borders. Both left, top, right, bottom.
    readonly property color shadow: smoked ? Qt.rgba(0, 0, 0, 0.55) : Qt.rgba(50 / 255, 30 / 255, 110 / 255, 0.28)
    readonly property real shadowY: smoked ? 24 : 30
    readonly property real shadowBlur: smoked ? 60 : 70
    readonly property url shadowSource: smoked ? "shadows/smoked.png" : "shadows/liquid.png"
    readonly property var shadowMargins: smoked ? [68, 44, 68, 92] : [78, 48, 78, 108]
    readonly property var shadowSlices: smoked ? [199, 199, 199, 223] : [229, 229, 229, 259]
    // The sheen's band (Liquid Glass) or shimmer (Smoked glass).
    readonly property color sheen: smoked ? Qt.rgba(196 / 255, 181 / 255, 253 / 255, 0.03) : Qt.rgba(1, 1, 1, 0.50)
    // One pass about every 8 s.
    readonly property int sheenPeriod: 8000
    // For the contrast check only: the sheen's brightest moment everywhere at
    // once, drawn flat, so text is measured over it too.
    property bool sheenAtPeak: false

    // Text
    readonly property color text: smoked ? "#f4f4f7" : "#15161c"
    readonly property color textSecondary: smoked ? "#b9bbc8" : "#33343f"
    readonly property color placeholder: smoked ? "#b9bbc8" : "#3d3f4b"
    readonly property color alert: smoked ? "#fecdd3" : "#701a35"

    // Accent: deep purple (lighter violet on Smoked glass).
    readonly property color accent: smoked ? "#a78bfa" : "#6d28d9"
    readonly property color mark: smoked ? "#8b5cf6" : "#7c3aed"
    readonly property color focus: smoked ? "#c4b5fd" : "#6d28d9"

    // Surfaces on the glass
    readonly property color field: smoked ? Qt.rgba(0, 0, 0, 0.28) : Qt.rgba(1, 1, 1, 0.55)
    readonly property color fieldRim: smoked ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(1, 1, 1, 0.85)
    readonly property color chip: smoked ? Qt.rgba(1, 1, 1, 0.07) : Qt.rgba(1, 1, 1, 0.70)
    readonly property color chipRim: smoked ? Qt.rgba(1, 1, 1, 0.14) : Qt.rgba(21 / 255, 22 / 255, 28 / 255, 0.10)
    readonly property color chipText: smoked ? "#d2d4de" : "#33343f"
    readonly property color track: smoked ? Qt.rgba(0, 0, 0, 0.25) : Qt.rgba(1, 1, 1, 0.35)
    readonly property color segment: smoked ? Qt.rgba(1, 1, 1, 0.14) : Qt.rgba(1, 1, 1, 0.92)
    readonly property color segmentText: smoked ? "#ffffff" : "#15161c"
    readonly property color segmentIdleText: smoked ? "#c3c5d1" : "#33343f"
    readonly property color segmentShadow: smoked ? Qt.rgba(0, 0, 0, 0.35) : Qt.rgba(40 / 255, 30 / 255, 90 / 255, 0.15)
    readonly property color card: smoked ? Qt.rgba(1, 1, 1, 0.05) : Qt.rgba(1, 1, 1, 0.50)
    readonly property color cardRim: smoked ? Qt.rgba(1, 1, 1, 0.07) : Qt.rgba(1, 1, 1, 0.90)
    readonly property color button: smoked ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(1, 1, 1, 0.80)
    readonly property color buttonRim: smoked ? Qt.rgba(1, 1, 1, 0.14) : Qt.rgba(21 / 255, 22 / 255, 28 / 255, 0.08)
    readonly property color divider: smoked ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(21 / 255, 22 / 255, 28 / 255, 0.08)
    readonly property color mic: smoked ? Qt.rgba(139 / 255, 92 / 255, 246 / 255, 0.14) : Qt.rgba(1, 1, 1, 0.60)
    readonly property color micRing: smoked ? "#a78bfa" : "#7c3aed"
    readonly property color micIcon: smoked ? "#c4b5fd" : "#6d28d9"

    // Status dots, by a card's tone.
    function toneColor(tone: string): color {
        switch (tone) {
        case "running":
            return smoked ? "#a78bfa" : "#7c3aed";
        case "approval":
        case "waiting":
            return smoked ? "#f5b446" : "#e8962a";
        case "done":
            return smoked ? "#5fd39a" : "#1f9d62";
        case "failed":
        case "disconnected":
            return smoked ? "#ff5a7e" : "#e0446a";
        default:
            return smoked ? "#8d8f9c" : "#8a8c98";
        }
    }
    // Small glass (the pill, the bubble, a drop's label): a soft shadow
    // drawn as rings around the glass, never under it.
    readonly property color compactShadow: smoked ? Qt.rgba(0, 0, 0, 0.17) : Qt.rgba(50 / 255, 30 / 255, 110 / 255, 0.07)
    readonly property real compactShadowY: smoked ? 6 : 5
    readonly property int compactShadowSteps: 12

    // The companion drop: a bead in the mark's colour with a light rim.
    readonly property color drop: mark
    readonly property color dropLight: smoked ? "#ddd6fe" : "#c4b5fd"
    readonly property color dropRim: smoked ? Qt.rgba(1, 1, 1, 0.55) : Qt.rgba(1, 1, 1, 0.85)
    readonly property color dropEdge: smoked ? Qt.rgba(0, 0, 0, 0.55) : Qt.rgba(76 / 255, 29 / 255, 149 / 255, 0.45)
    readonly property color pulse: mark
    // Ink: the mark's colour over a light halo, so it shows on any app.
    readonly property color ink: smoked ? "#8b5cf6" : "#6d28d9"
    readonly property color inkHalo: Qt.rgba(1, 1, 1, 0.85)
    readonly property color inkFill: smoked ? Qt.rgba(139 / 255, 92 / 255, 246 / 255, 0.16) : Qt.rgba(124 / 255, 58 / 255, 237 / 255, 0.14)
    // The pill's countdown ring: the accent.
    readonly property color ring: accent
    readonly property color ringTrack: smoked ? Qt.rgba(1, 1, 1, 0.14) : Qt.rgba(21 / 255, 22 / 255, 28 / 255, 0.12)
    readonly property color approve: smoked ? "#7c3aed" : "#6d28d9"
    readonly property color approveText: "#ffffff"

    // A card's number, as on its drop.
    readonly property color badge: smoked ? "#7c3aed" : "#6d28d9"
    readonly property color badgeText: "#ffffff"
    readonly property color stopDot: smoked ? "#ff5a7e" : "#e0446a"
}
