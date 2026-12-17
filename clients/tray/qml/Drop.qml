// The companion drop: a small glass bead whose tip marks where its assistant
// works. It flies to each new target as the Mac app's drop does (eased, on
// an arc that rises up the screen, tilted toward travel), pulses while
// working, and moves by Airglide's motion states: calm breathing at 0.45 of
// the depth while waiting for approval, a hesitating rhythm while the brain
// is away mid-task, still on error. Reduce motion stops all of it.
//
// The item sits at the tip (its own 0, 0); the bead lies below and right of
// it, so it never covers what it marks. Its label and say bubble sit beside.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Shapes

Item {
    id: drop

    property Theme theme: Theme {}
    property int aid: 0
    property int number: 1
    // More than one assistant is open: the drop shows its number.
    property bool numbered: false
    // working, review, waiting, retrying, error, done or idle.
    property string motion: "idle"
    property bool busy: false
    // Where it points ({x, y} on this screen), or null: it rests at `home`.
    property var target: null
    property point home: Qt.point(0, 0)
    property string label: ""
    property string say: ""
    // Counts what it said: the same words said again show again.
    property int sayId: 0
    // A long outage: the hesitating rhythm stops after this, the drop stays still.
    property int retryMotionMs: 20000
    // How long a drop stays in its last state after its task ends.
    property int lingerMs: 4000

    readonly property point goal: target ? Qt.point(target.x, target.y) : home
    // Where the tip is now (it starts at its goal, then flies).
    property point tip
    property bool ready: false
    property bool lingering: false
    readonly property bool shown: busy || motion === "retrying" || lingering || bubble.showing
    readonly property bool onScreen: visible && Window.visibility !== Window.Hidden
    property bool retryTired: false
    readonly property bool moving: onScreen && !theme.reduceMotion && ["working", "review", "waiting", "retrying"].indexOf(motion) >= 0 && !(motion === "retrying" && retryTired)
    // -1 .. 1: the breath now (0 while still).
    property real phase: 0
    readonly property real breath: moving ? wave(motion, phase) : 0

    // The flight under way: {start, control, end, duration} in ms.
    property var flight: null
    property real progress: 1
    readonly property bool flying: flightAnimation.running

    // Airglide's motion (Motion.swift): the breath at time t, by state.
    function wave(state: string, t: real): real {
        const raw = Math.sin(t);
        switch (state) {
        case "working":
            return raw;
        case "review":
        case "waiting":
            // Calm, poised breathing while waiting for an answer.
            return raw * 0.45;
        case "retrying":
            // A hesitating rhythm while reconnecting.
            return raw * (0.65 + 0.35 * Math.sin(t * 0.5));
        default:
            return 0;
        }
    }

    // The Mac app's flight (Flight.swift): a quadratic Bezier from s to t
    // whose control point is lifted up the screen.
    function plan(s: point, t: point): var {
        const dx = t.x - s.x, dy = t.y - s.y;
        const d = Math.max(0.001, Math.hypot(dx, dy));
        let nx = -dy / d, ny = dx / d;
        if (ny > 0 || (ny === 0 && nx > 0)) {
            nx = -nx;
            ny = -ny;
        }
        const lift = Math.min(d * 0.22, 110);
        return {
            start: s,
            control: Qt.point((s.x + t.x) / 2 + nx * lift, (s.y + t.y) / 2 + ny * lift),
            end: t,
            duration: Math.min(Math.max(d / 900, 0.55), 1.2) * 1000
        };
    }

    function ease(u: real): real {
        return u < 0.5 ? 4 * u * u * u : 1 - Math.pow(-2 * u + 2, 3) / 2;
    }

    function along(f: var, e: real): point {
        const a = (1 - e) * (1 - e), b = 2 * (1 - e) * e, c = e * e;
        return Qt.point(a * f.start.x + b * f.control.x + c * f.end.x, a * f.start.y + b * f.control.y + c * f.end.y);
    }

    // Degrees to tilt toward travel at linear progress u (at most 40).
    function tilt(f: var, u: real): real {
        if (!f)
            return 0;
        const e = ease(u);
        const tx = 2 * (1 - e) * (f.control.x - f.start.x) + 2 * e * (f.end.x - f.control.x);
        const ty = 2 * (1 - e) * (f.control.y - f.start.y) + 2 * e * (f.end.y - f.control.y);
        let angle = Math.atan2(ty, tx) * 180 / Math.PI + 135;
        while (angle > 180)
            angle -= 360;
        while (angle < -180)
            angle += 360;
        return Math.max(-40, Math.min(40, angle * Math.sin(Math.PI * u)));
    }

    function fly(to: point) {
        if (flight && flight.end.x === to.x && flight.end.y === to.y)
            return;
        flightAnimation.stop();
        if (theme.reduceMotion || !shown || (to.x === tip.x && to.y === tip.y)) {
            flight = null;
            progress = 1;
            tip = to;
            return;
        }
        flight = plan(tip, to);
        flightAnimation.duration = flight.duration;
        flightAnimation.restart();
    }

    Component.onCompleted: {
        tip = goal;
        ready = true;
        if (motion === "retrying")
            retryTimer.start();
    }
    onGoalChanged: if (ready)
        fly(goal)
    onProgressChanged: if (flight)
        tip = along(flight, ease(progress))
    onBusyChanged: {
        if (busy) {
            lingering = false;
            linger.stop();
        } else {
            lingering = true;
            linger.restart();
        }
    }
    onMovingChanged: if (!moving)
        phase = 0
    onMotionChanged: {
        retryTired = false;
        if (motion === "retrying")
            retryTimer.restart();
        else
            retryTimer.stop();
    }

    x: tip.x
    y: tip.y
    visible: shown
    objectName: "drop-" + aid
    Accessible.ignored: true

    NumberAnimation {
        id: flightAnimation
        target: drop
        property: "progress"
        from: 0
        to: 1
        onFinished: drop.flight = null
    }

    NumberAnimation on phase {
        running: drop.moving
        from: 0
        to: 4 * Math.PI
        // Two breaths of 3.6 s (the Mac app's breathing).
        duration: 7200
        loops: Animation.Infinite
    }

    // Runs only while retrying.
    Timer {
        id: retryTimer
        interval: drop.retryMotionMs
        onTriggered: drop.retryTired = true
    }

    Timer {
        id: linger
        interval: drop.lingerMs
        onTriggered: drop.lingering = false
    }

    // A ring that grows and fades from the bead while it works.
    Rectangle {
        id: pulse
        objectName: "pulse"
        x: 11 - width / 2
        y: 11 - height / 2
        width: 30
        height: 30
        radius: 15
        color: "transparent"
        border.color: drop.theme.pulse
        border.width: 2
        visible: drop.moving && drop.motion === "working"
        scale: 1
        opacity: 0

        ParallelAnimation {
            running: pulse.visible
            loops: Animation.Infinite
            NumberAnimation {
                target: pulse
                property: "scale"
                from: 0.8
                to: 2.1
                duration: 1600
                easing.type: Easing.OutCubic
            }
            NumberAnimation {
                target: pulse
                property: "opacity"
                from: 0.55
                to: 0
                duration: 1600
                easing.type: Easing.OutCubic
            }
        }
    }

    // The bead, turned so its tip points up and left at (0, 0).
    Item {
        id: bead
        rotation: -45 + drop.tilt(drop.flight, drop.progress)
        scale: (1 + 0.06 * drop.breath) * (drop.flight ? 1 + 0.12 * Math.sin(Math.PI * drop.progress) : 1)
        transformOrigin: Item.TopLeft

        Shape {
            // The drop mark (as in the popover's header), 30 px tall from tip to base.
            x: -32 * 30 / 52
            y: -6 * 30 / 52
            width: 64
            height: 64
            scale: 30 / 52
            transformOrigin: Item.TopLeft
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeColor: drop.theme.dropEdge
                strokeWidth: 2
                fillGradient: LinearGradient {
                    x1: 14
                    y1: 10
                    x2: 50
                    y2: 58
                    GradientStop {
                        position: 0
                        color: drop.theme.dropLight
                    }
                    GradientStop {
                        position: 1
                        color: drop.theme.drop
                    }
                }
                PathSvg {
                    path: "M32 6 C32 6 14 28 14 40 a18 18 0 0 0 36 0 C50 28 32 6 32 6 Z"
                }
            }
            ShapePath {
                strokeWidth: -1
                fillColor: drop.theme.dropRim
                PathSvg {
                    path: "M21 38 a4 7 0 1 0 8 0 a4 7 0 1 0 -8 0 Z"
                }
            }
        }
    }

    Rectangle {
        id: badge
        objectName: "badge"
        x: 16
        y: 16
        width: 18
        height: 18
        radius: 9
        color: drop.theme.badge
        border.color: drop.theme.dropRim
        border.width: 1
        visible: drop.numbered

        Text {
            objectName: "badgeText"
            anchors.centerIn: parent
            text: String(drop.number)
            color: drop.theme.badgeText
            font.pixelSize: 10
            font.weight: Font.Bold
        }
    }

    // Beside the bead, on whichever side has room.
    readonly property real room: parent ? parent.width - tip.x : 1e6
    readonly property bool flipped: room < 340

    Glass {
        id: labelChip
        objectName: "label"
        theme: drop.theme
        compact: true
        visible: drop.busy && drop.label !== ""
        x: drop.flipped ? -width - 12 : 38
        y: 2
        width: labelText.implicitWidth + 22
        height: 26
        radius: 13

        Text {
            id: labelText
            anchors.centerIn: parent
            text: drop.label
            color: drop.theme.text
            font.pixelSize: 12
            font.weight: Font.DemiBold
        }
    }

    SayBubble {
        id: bubble
        theme: drop.theme
        text: drop.say
        serial: drop.sayId
        x: drop.flipped ? -width - 12 : 38
        y: labelChip.visible ? 36 : 4
    }
}
