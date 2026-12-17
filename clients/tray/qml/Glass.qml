// One slab of glass: shadow, tint, readability floor, sheen and rim, with its
// content on top. `compact` is for small glass (the pill, the bubble): its
// shadow is a few soft rings outside the glass, which fit any size. Blur behind the window is the platform's (Task 12); this is
// the part every desktop gets.
//
// The shadow is a nine-slice picture (scripts/shadows.py) of the slab's
// shadow with the slab cut out, so it never darkens the tint (as CSS
// box-shadow) and costs one texture, no blur. The rim is painted once per
// size or look; the sheen is the only thing that moves, and only while the
// glass is on screen and the system allows motion.
pragma ComponentBehavior: Bound
import QtQuick

Item {
    id: glass

    property Theme theme: Theme {}
    property real radius: theme.radius
    // Small glass: the nine-slice shadow needs about 300 x 330 px; rings
    // need nothing.
    property bool compact: false
    readonly property color tint: theme.tint
    readonly property bool onScreen: visible && Window.visibility !== Window.Hidden
    readonly property bool animated: onScreen && !theme.reduceMotion
    default property alias content: body.data

    // The rim depends on these; a change repaints it once.
    readonly property string rimKey: [width, height, radius, theme.rim, theme.rimTop].join(" ")
    onRimKeyChanged: rim.requestPaint()

    BorderImage {
        visible: !glass.compact
        anchors.fill: parent
        anchors.leftMargin: -glass.theme.shadowMargins[0]
        anchors.topMargin: -glass.theme.shadowMargins[1]
        anchors.rightMargin: -glass.theme.shadowMargins[2]
        anchors.bottomMargin: -glass.theme.shadowMargins[3]
        source: glass.theme.shadowSource
        border.left: glass.theme.shadowSlices[0]
        border.top: glass.theme.shadowSlices[1]
        border.right: glass.theme.shadowSlices[2]
        border.bottom: glass.theme.shadowSlices[3]
    }

    // Rings from the glass outwards, fading, moved down as far as each can
    // go without reaching under the glass. Each is twice as wide as the step
    // between them, so the ones moved down leave no gaps.
    Repeater {
        model: glass.compact ? glass.theme.compactShadowSteps : 0

        Rectangle {
            required property int index
            readonly property real step: 1.5
            readonly property real grow: (index + 1) * step
            readonly property real down: Math.min(grow - step, glass.theme.compactShadowY)
            readonly property real fade: Math.exp(-Math.pow((index + 0.5) / glass.theme.compactShadowSteps * 2.2, 2))
            x: -grow
            y: -grow + down
            width: glass.width + 2 * grow
            height: glass.height + 2 * grow
            radius: glass.radius + grow
            color: "transparent"
            border.width: Math.min(2 * step, grow)
            border.color: Qt.rgba(glass.theme.compactShadow.r, glass.theme.compactShadow.g, glass.theme.compactShadow.b, glass.theme.compactShadow.a * fade)
        }
    }

    Rectangle {
        anchors.fill: parent
        radius: glass.radius
        color: glass.theme.tint
    }

    Rectangle {
        anchors.fill: parent
        radius: glass.radius
        color: glass.theme.floor
    }

    // The sheen at its peak under every pixel (the contrast check's worst case).
    Rectangle {
        anchors.fill: parent
        radius: glass.radius
        visible: glass.theme.sheenAtPeak
        color: glass.theme.sheen
    }

    // The sheen needs the GPU scene graph; the software one (and tests) skip it.
    Loader {
        anchors.fill: parent
        active: glass.animated && GraphicsInfo.api !== GraphicsInfo.Software
        sourceComponent: ShaderEffect {
            property size size: Qt.size(width, height)
            property real radius: glass.radius
            property real phase
            property color tone: glass.theme.sheen
            fragmentShader: "shaders/sheen.frag.qsb"

            SequentialAnimation on phase {
                loops: Animation.Infinite
                NumberAnimation {
                    from: 0
                    to: 1
                    duration: 2600
                    easing.type: Easing.InOutSine
                }
                PauseAnimation {
                    duration: glass.theme.sheenPeriod - 2600
                }
            }
        }
    }

    // A 1 px rim, brighter at the top, where the light comes from.
    Canvas {
        id: rim
        anchors.fill: parent
        onPaint: {
            const ctx = getContext("2d");
            ctx.reset();
            const light = ctx.createLinearGradient(0, 0, 0, height);
            light.addColorStop(0, glass.theme.rimTop);
            light.addColorStop(Math.min(1, 2 * glass.radius / Math.max(1, height)), glass.theme.rim);
            light.addColorStop(1, glass.theme.rim);
            ctx.strokeStyle = light;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.roundedRect(0.5, 0.5, width - 1, height - 1, glass.radius - 0.5, glass.radius - 0.5);
            ctx.stroke();
        }
    }

    Item {
        id: body
        anchors.fill: parent
    }
}
