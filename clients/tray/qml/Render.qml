// `freefall-tray --render popover <light|dark> <background.png> <out.png>
// [peak] [blur]`: the popover over a background, offscreen, for
// scripts/contrast.py and for looking at. `peak` draws the sheen at its
// brightest everywhere; `blur` uses the look's floor for a blurred desktop
// (the background must then be blurred already). Writes the picture, the same picture with every text run hidden
// (<out>.notext.png), and prints the text runs on one `RUNS` line.
import QtQuick

Window {
    id: scene

    // Set by main.rs (initial properties).
    property string look: "LiquidGlass"
    property url background
    property string out
    property bool sheenPeak: false
    property bool blurBehind: false

    visible: true
    color: "black"
    width: 360 + 2 * 80
    height: popover.implicitHeight + 40 + 120

    Image {
        anchors.fill: parent
        source: scene.background
        fillMode: Image.PreserveAspectCrop
        horizontalAlignment: Image.AlignLeft
        verticalAlignment: Image.AlignTop
    }

    Theme {
        id: theme
        look: scene.look
        // Renders are stills.
        reduceMotion: true
        sheenAtPeak: scene.sheenPeak
        blurBehind: scene.blurBehind
    }

    // Every kind of text the popover shows, in every tone a card takes.
    Popover {
        id: popover
        x: 80
        y: 40
        width: 360
        height: implicitHeight
        theme: theme
        mode: "background"
        targetName: "Files"
        refusal: "Already 3 requests waiting. Wait or say stop."
        headline: "Waiting for you"
        headlineTone: "approval"
        cards: [
            {
                aid: 0,
                number: 1,
                title: "Search for Jev",
                status: "Working",
                tone: "running",
                detail: "Typed \"Jev\"",
                queued: 2,
                busy: true,
                closable: false
            },
            {
                aid: 1,
                number: 2,
                title: "Empty the trash",
                status: "Waiting for you",
                tone: "approval",
                detail: "Delete 12 files",
                queued: 0,
                busy: true,
                closable: true
            },
            {
                aid: 2,
                number: 3,
                title: "Rename the photos",
                status: "Brain disconnected",
                tone: "disconnected",
                detail: "",
                queued: 0,
                busy: false,
                closable: true
            }
        ]
    }

    // Visible text runs: where they are, their colour and opacity.
    function runs(item, found) {
        if (!item.visible)
            return found;
        const text = "text" in item && "contentWidth" in item && "color" in item && "font" in item;
        if (text && String(item.text) !== "") {
            let opacity = 1;
            for (let p = item; p; p = p.parent)
                opacity *= p.opacity;
            const w = Math.min(item.contentWidth, item.width);
            const h = Math.min(item.contentHeight, item.height);
            const align = item.horizontalAlignment;
            const dx = align === Text.AlignRight ? item.width - w : (align === Text.AlignHCenter ? (item.width - w) / 2 : 0);
            const valign = item.verticalAlignment;
            const dy = valign === Text.AlignBottom ? item.height - h : (valign === Text.AlignVCenter ? (item.height - h) / 2 : 0);
            const at = item.mapToItem(scene.contentItem, dx, dy);
            found.push({
                text: String(item.text),
                x: at.x,
                y: at.y,
                w: w,
                h: h,
                color: [Math.round(item.color.r * 255), Math.round(item.color.g * 255), Math.round(item.color.b * 255), item.color.a],
                opacity: opacity,
                item: item
            });
        }
        for (let i = 0; i < item.children.length; ++i)
            runs(item.children[i], found);
        return found;
    }

    function fail(why) {
        console.error("render: " + why);
        Qt.exit(1);
    }

    // Takes the focus from the task field, so no text cursor is drawn.
    Item {
        id: focusSink
    }

    Timer {
        // Let the scene settle (layout, images) before the first picture.
        interval: 300
        running: true
        onTriggered: {
            focusSink.forceActiveFocus();
            if (!scene.contentItem.grabToImage(shown => {
                if (!shown.saveToFile(scene.out))
                    return scene.fail("cannot write " + scene.out);
                const found = scene.runs(scene.contentItem, []);
                for (const run of found)
                    run.item.opacity = 0;
                const plain = scene.out.replace(/\.png$/, "") + ".notext.png";
                if (!scene.contentItem.grabToImage(hidden => {
                    if (!hidden.saveToFile(plain))
                        return scene.fail("cannot write " + plain);
                    const list = found.map(r => ({
                        text: r.text,
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                        color: r.color,
                        opacity: r.opacity
                    }));
                    console.info("RUNS " + JSON.stringify({
                        width: scene.width,
                        height: scene.height,
                        runs: list
                    }));
                    Qt.quit();
                }))
                    scene.fail("cannot grab");
            }))
                scene.fail("cannot grab");
        }
    }
}
