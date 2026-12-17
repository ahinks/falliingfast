// One ink line on a screen's overlay: a circle, an arrow or a highlight, in
// the mark's colour over a light halo so it shows on any app. Drawn, never
// input; its assistant's side clears it when the task ends.
import QtQuick
import QtQuick.Shapes

Shape {
    id: ink

    property Theme theme: Theme {}
    // {kind, x, y, w, h, x2, y2, r} in this screen's pixels.
    property var mark: ({})

    readonly property string kind: mark.kind || ""
    readonly property string path: {
        const m = mark;
        switch (kind) {
        case "circle":
            return "M " + (m.x + m.r) + " " + m.y + " A " + m.r + " " + m.r + " 0 1 0 " + (m.x - m.r) + " " + m.y + " A " + m.r + " " + m.r + " 0 1 0 " + (m.x + m.r) + " " + m.y + " Z";
        case "highlight":
            return "M " + m.x + " " + m.y + " h " + m.w + " v " + m.h + " h " + (-m.w) + " Z";
        case "arrow":
            {
                const angle = Math.atan2(m.y2 - m.y, m.x2 - m.x);
                const head = a => (m.x2 - 14 * Math.cos(angle + a)) + " " + (m.y2 - 14 * Math.sin(angle + a));
                return "M " + m.x + " " + m.y + " L " + m.x2 + " " + m.y2 + " M " + head(0.5) + " L " + m.x2 + " " + m.y2 + " L " + head(-0.5);
            }
        default:
            return "";
        }
    }

    preferredRendererType: Shape.CurveRenderer
    Accessible.ignored: true

    ShapePath {
        strokeColor: ink.theme.inkHalo
        strokeWidth: 7
        fillColor: "transparent"
        capStyle: ShapePath.RoundCap
        joinStyle: ShapePath.RoundJoin
        PathSvg {
            path: ink.path
        }
    }

    ShapePath {
        strokeColor: ink.theme.ink
        strokeWidth: 3
        fillColor: ink.kind === "highlight" ? ink.theme.inkFill : "transparent"
        capStyle: ShapePath.RoundCap
        joinStyle: ShapePath.RoundJoin
        PathSvg {
            path: ink.path
        }
    }
}
