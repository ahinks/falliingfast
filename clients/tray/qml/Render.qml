// `freefall-tray --render <popover|activity|settings|overlay> <light|dark> <background.png>
// <out.png> [peak] [blur]`: the popover, the Settings window (every section
// open), or the overlay's pieces (drops in
// three states with labels and bubbles, a confirm pill, ink), over a
// background, offscreen, for scripts/contrast.py and for looking at. `peak` draws the sheen at its
// brightest everywhere; `blur` uses the look's floor for a blurred desktop
// (the background must then be blurred already). Writes the picture, the same picture with every text run hidden
// (<out>.notext.png), and prints the text runs on one `RUNS` line.
import QtQuick

Window {
    id: scene

    // Set by main.rs (initial properties).
    property string component: "popover"
    property string look: "LiquidGlass"
    property url background
    property string out
    property bool sheenPeak: false
    property bool blurBehind: false

    visible: true
    color: "black"
    readonly property bool overlay: component === "overlay"
    readonly property bool settings: component === "settings"
    width: overlay ? 720 : (settings ? 560 + 2 * 80 : 360 + 2 * 80)
    height: overlay ? 500 : (settings ? settingsPanel.implicitHeight + 40 + 120 : popover.implicitHeight + 40 + 120)

    Image {
        anchors.fill: parent
        source: scene.background
        fillMode: Image.PreserveAspectCrop
        horizontalAlignment: Image.AlignLeft
        verticalAlignment: Image.AlignTop
    }

    Theme {
        id: looks
        look: scene.look
        // Renders are stills.
        reduceMotion: true
        sheenAtPeak: scene.sheenPeak
        blurBehind: scene.blurBehind
    }

    // Every kind of text the popover shows, in every tone a card takes.
    Popover {
        id: popover
        visible: !scene.overlay && !scene.settings
        x: 80
        y: 40
        width: 360
        height: implicitHeight
        theme: looks
        mode: "background"
        targetName: "Files"
        refusal: "Already 3 requests waiting. Wait or say stop."
        headline: "Waiting for you"
        headlineTone: "approval"
        // `activity`: the Activity view, with every kind of row it shows.
        activityShown: scene.component === "activity"
        activityExpanded: true
        activity: [
            {
                title: "Open the downloads folder",
                state: "done",
                time: "140 ms",
                calls: "No model",
                tokens: "",
                scope: "",
                cost: "",
                badges: ["Instant"]
            },
            {
                title: "Find the invoice from March and click Download",
                state: "done",
                time: "8.2 s",
                calls: "4 model calls",
                tokens: "at least 5,200 tokens in, 310 out",
                scope: "Main model + pointer",
                cost: "at least $0.0042",
                badges: ["Local pointer"],
                modality: "Voice",
                kinds: [
                    {
                        name: "Main model",
                        text: "3 calls \u00b7 5,000 tokens in (4,000 cached), 300 out \u00b7 2 screenshots \u00b7 $0.0040"
                    },
                    {
                        name: "Speech to text",
                        text: "1 call \u00b7 2.4 s of audio \u00b7 $0.0002"
                    }
                ]
            },
            {
                title: "Empty the trash",
                state: "stopped",
                time: "1 min 12 s",
                calls: "3 model calls",
                tokens: "12,480 tokens in, 920 out",
                scope: "Main model",
                cost: "",
                badges: ["Dexter"]
            }
        ]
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
                closable: false,
                instant: true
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
                closable: true,
                instant: false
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
                closable: true,
                instant: false
            }
        ]
    }

    // Settings with every kind of text it shows: a remote server's warning,
    // a saved key, results, an error and Drive's consent.
    SettingsWindow {
        id: settingsPanel
        visible: scene.settings
        x: 80
        y: 40
        width: 560
        height: implicitHeight
        theme: looks
        scrolling: false
        view: ({
                providers: [
                    {
                        name: "OpenRouter",
                        needs_key: true
                    },
                    {
                        name: "Local",
                        needs_key: false
                    }
                ],
                provider: "Local",
                model: "",
                default_model: "qwen2.5vl:7b",
                key_hint: "Runs on this computer or your network, no key needed",
                needs_key: false,
                key_saved: false,
                openai_key_saved: true,
                openai_key_extra: true,
                local: {
                    vendors: ["ollama", "lmstudio", "vllm", "openai-compatible"],
                    vendor: "ollama",
                    address: "http://192.168.1.20:11434",
                    allow_cleartext: false,
                    warning: "Screenshots would cross your network unencrypted. Use https, an SSH tunnel, or allow it below.",
                    cleartext: true
                },
                pointer: {
                    mode: "auto",
                    fixed: -1,
                    servers: [
                        {
                            name: "home-box",
                            url: "ws://100.64.0.2:8770/ws",
                            allow_cleartext: true,
                            key_saved: true,
                            warning: "Screenshots would cross your network unencrypted. Use https, an SSH tunnel, or allow it below.",
                            cleartext: true
                        }
                    ],
                    status: "Using home-box, 180 ms per step",
                    testing: false,
                    results: [
                        {
                            name: "this PC",
                            text: "nothing is running here",
                            ok: false
                        },
                        {
                            name: "home-box",
                            text: "180 ms",
                            ok: true
                        }
                    ],
                    note: "Works in Private mode. Frames of the chosen app go to this server."
                },
                engines: {
                    dexter: {
                        installed: true,
                        size: "Downloads about 5.1 GB: the model 4.5 GB and PyTorch for the processor (CPU) about 600 MB.",
                        job: {
                            running: false,
                            step: "",
                            fraction: -1
                        },
                        status: "This PC is too slow for Dexter-1: one step takes 9.8 s, and it needs under 700 ms. Normal clicking is used. Remove it to free 5.1 GB?",
                        too_slow: true,
                        message: "",
                        can_install: true
                    },
                    small: {
                        model: "qwen3-vl:2b-instruct",
                        size: "Downloads about 1.9 GB through Ollama.",
                        ollama: true,
                        link: "https://ollama.com/download",
                        missing: "",
                        job: {
                            running: true,
                            step: "Downloading qwen3-vl:2b-instruct",
                            fraction: 0.42
                        },
                        in_use: false,
                        message: "Ollama could not download the model: connection reset"
                    }
                },
                mcp: {
                    on: true,
                    starting: false,
                    running: true,
                    url: "http://127.0.0.1:8766/mcp",
                    error: "Port 8766 is in use by another program.",
                    token_saved: true
                },
                speak_replies: true,
                ptt_key: "Ctrl+Space",
                look: "FollowSystem",
                confirm_countdown_s: 10,
                confirmations: false,
                hard_blocks: false,
                offline_check: true,
                start_at_login: false,
                drive_consent: true,
                drive_platform: true,
                banner: "Add your OpenRouter key in Settings to start Falling Fast.",
                message: "",
                keyring_error: ""
            })
    }

    // The overlay's pieces, as they show over an app.
    Item {
        id: overlayScene
        anchors.fill: parent
        visible: scene.overlay

        Ink {
            theme: looks
            mark: ({
                    kind: "highlight",
                    x: 40,
                    y: 30,
                    w: 220,
                    h: 54
                })
        }
        Ink {
            theme: looks
            mark: ({
                    kind: "circle",
                    x: 600,
                    y: 70,
                    r: 34
                })
        }
        Ink {
            theme: looks
            mark: ({
                    kind: "arrow",
                    x: 470,
                    y: 150,
                    x2: 560,
                    y2: 95
                })
        }

        Drop {
            theme: looks
            aid: 0
            number: 1
            numbered: true
            motion: "working"
            busy: true
            target: Qt.point(70, 120)
            label: "Clicking Save"
            say: "I found the file. Saving it now."
        }
        Drop {
            theme: looks
            aid: 1
            number: 2
            numbered: true
            motion: "review"
            busy: true
            target: Qt.point(420, 230)
            label: "Waiting for you"
        }
        Drop {
            theme: looks
            aid: 2
            number: 3
            numbered: true
            motion: "error"
            busy: false
            target: Qt.point(640, 300)
            say: "I could not find that button."
        }

        ConfirmPill {
            x: 40
            y: 370
            theme: looks
            summary: "Delete 12 files from Downloads, including the two zip archives you saved last week"
            number: 2
            numbered: true
            settingSeconds: 10
            brainSeconds: 30
        }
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
