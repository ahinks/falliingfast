// The README's pictures of the tray app: the app's own QML (../../qml) with
// made-up requests, over a made-up desktop. readme_images.py draws each scene
// twice, over the plain desktop and over a blurred one, and keeps the blurred
// one inside the glass, as KWin does. Not part of the app.
import QtQuick
import QtQuick.Shapes
import "../../qml"

Item {
    id: scene

    // Set by readme_images.py.
    property string name: "hero"
    property bool dark: false
    property url backdrop
    // The tray app's own pieces. Off for the desktop alone, which is blurred.
    property bool glassShown: true
    // The app windows. Off over the blurred desktop, which has them already.
    property bool propsShown: true

    readonly property var sizes: ({
            "hero": [1600, 800],
            "popover": [900, 830],
            "confirm": [1200, 640],
            "activity": [900, 600],
            "settings": [900, 1000],
            "looks": [1600, 880],
            "how-it-works": [1600, 860]
        })
    width: sizes[name][0]
    height: sizes[name][1]

    readonly property color ink: dark ? "#f4f4f7" : "#15161c"
    readonly property color soft: dark ? "#b9bbc8" : "#454754"
    readonly property color violet: dark ? "#a78bfa" : "#6d28d9"

    Theme {
        id: looks
        look: scene.dark ? "SmokedGlass" : "LiquidGlass"
        reduceMotion: true
        blurBehind: true
    }
    Theme {
        id: liquid
        look: "LiquidGlass"
        reduceMotion: true
        blurBehind: true
    }
    Theme {
        id: smoked
        look: "SmokedGlass"
        reduceMotion: true
        blurBehind: true
    }

    // Where the glass is, for the blur: [x, y, w, h, radius] each.
    function glassAreas(item, found) {
        if (!item.visible)
            return found;
        if ("rimKey" in item && "compact" in item) {
            const at = item.mapToItem(scene, 0, 0);
            const k = item.mapToItem(scene, 1, 0).x - at.x;
            found.push([at.x, at.y, item.width * k, item.height * k, item.radius * k]);
        }
        for (let i = 0; i < item.children.length; ++i)
            glassAreas(item.children[i], found);
        return found;
    }
    function areas(): string {
        return JSON.stringify(glassAreas(scene, []));
    }

    readonly property var threeCards: [
        {
            aid: 0,
            number: 1,
            title: "Rename the photos by date",
            status: "Working",
            tone: "running",
            detail: "Typed \"2026-12-18 team\"",
            queued: 1,
            busy: true,
            closable: false,
            instant: false
        },
        {
            aid: 1,
            number: 2,
            title: "Clean up Downloads",
            status: "Waiting for you",
            tone: "approval",
            detail: "Delete 2 zip archives",
            queued: 0,
            busy: true,
            closable: true,
            instant: false
        },
        {
            aid: 2,
            number: 3,
            title: "Scroll down",
            status: "Done",
            tone: "done",
            detail: "",
            queued: 0,
            busy: false,
            closable: true,
            instant: true
        }
    ]
    readonly property var usage: [
        {
            title: "What is 15 percent of 80",
            state: "done",
            time: "140 ms",
            calls: "No model",
            tokens: "",
            scope: "",
            cost: "",
            badges: ["Instant"]
        },
        {
            title: "Find the invoice from March and open it",
            state: "done",
            time: "8.2 s",
            calls: "4 model calls",
            tokens: "5,200 tokens in, 310 out",
            scope: "Main model + pointer",
            cost: "$0.0042",
            badges: ["Local pointer"],
            modality: "Voice",
            kinds: [
                {
                    name: "Main model",
                    text: "2 calls \u00b7 5,200 tokens in (4,000 cached), 310 out \u00b7 2 screenshots \u00b7 $0.0040"
                },
                {
                    name: "Pointer",
                    text: "1 call \u00b7 1 screenshot"
                },
                {
                    name: "Speech to text",
                    text: "1 call \u00b7 2.4 s of audio \u00b7 $0.0002"
                }
            ]
        }
    ]

    // The desktop.
    Image {
        anchors.fill: parent
        source: scene.backdrop
        fillMode: Image.PreserveAspectCrop
    }

    component Title: Text {
        property int size: 60
        color: scene.ink
        font.pixelSize: size
        font.weight: Font.Bold
        font.letterSpacing: -size * 0.045
        lineHeight: 0.94
    }
    component Sub: Text {
        color: scene.soft
        font.pixelSize: 26
        lineHeight: 1.35
    }

    // Spoken request.
    component Said: Rectangle {
        id: said
        property string words
        width: line.width + 40
        height: 46
        radius: 23
        color: scene.dark ? "#2a2638" : "#f3eefe"
        border.width: 1
        border.color: scene.dark ? "#4c4470" : "#d9cbfb"

        Row {
            id: line
            anchors.centerIn: parent
            spacing: 12

            Row {
                spacing: 3
                anchors.verticalCenter: parent.verticalCenter

                Repeater {
                    model: [8, 16, 22, 12, 18, 9]

                    Rectangle {
                        required property int modelData
                        width: 3.5
                        height: modelData
                        radius: 1.75
                        color: scene.violet
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }
            }
            Text {
                text: said.words
                color: scene.ink
                font.pixelSize: 18
                font.weight: Font.Medium
            }
        }
    }

    // 1. Hero
    Item {
        anchors.fill: parent
        visible: scene.name === "hero"

        Title {
            x: 90
            y: 170
            text: "Talk,\nit clicks."
            size: 118
        }
        Sub {
            x: 96
            y: 500
            text: "Now in your system tray, on\nKDE Plasma and Windows. Any model."
        }
        AppWindow {
            visible: scene.propsShown
            x: 700
            y: 96
            width: 640
            height: 460
            dark: scene.dark
            selected: 0
        }
        Said {
            x: 780
            y: 640
            words: "Open the invoice from March"
        }
        Popover {
            visible: scene.name === "hero" && scene.glassShown
            x: 1170
            y: 250
            width: 360
            height: implicitHeight
            theme: looks
            mode: "background"
            targetName: "Files"
            headline: "Working"
            headlineTone: "running"
            cards: [
                {
                    aid: 0,
                    number: 1,
                    title: "Open the invoice from March",
                    status: "Working",
                    tone: "running",
                    detail: "Opening Invoice March.pdf",
                    queued: 0,
                    busy: true,
                    closable: false,
                    instant: false
                }
            ]
        }
        Item {
            visible: scene.glassShown
            anchors.fill: parent

            Drop {
                theme: looks
                aid: 0
                motion: "working"
                busy: true
                target: Qt.point(945, 184)
                label: "Opening the invoice"
            }
        }
    }

    // 2. Three assistants
    Item {
        anchors.fill: parent
        visible: scene.name === "popover"

        AppWindow {
            visible: scene.propsShown
            x: 40
            y: 60
            width: 620
            height: 480
            dark: scene.dark
        }
        Popover {
            visible: scene.name === "popover" && scene.glassShown
            x: 450
            y: 90
            width: 380
            height: implicitHeight
            theme: looks
            mode: "background"
            targetName: "Files"
            headline: "Waiting for you"
            headlineTone: "approval"
            cards: scene.threeCards
        }
    }

    // 3. Confirm pill
    Item {
        anchors.fill: parent
        visible: scene.name === "confirm"

        AppWindow {
            visible: scene.propsShown
            x: 210
            y: 60
            width: 780
            height: 450
            dark: scene.dark
            selected: 5
        }
        Item {
            visible: scene.glassShown
            anchors.fill: parent

            Drop {
                theme: looks
                aid: 1
                number: 2
                numbered: true
                motion: "review"
                busy: true
                target: Qt.point(560, 346)
                label: "Waiting for you"
            }
            ConfirmPill {
                x: (parent.width - width) / 2
                y: 480
                theme: looks
                summary: "Delete 2 zip archives from Downloads"
                number: 2
                numbered: true
                settingSeconds: 10
                brainSeconds: 30
            }
        }
    }

    // 4. Activity
    Popover {
        visible: scene.name === "activity" && scene.glassShown
        x: (parent.width - width) / 2
        y: 60
        width: 400
        height: implicitHeight
        theme: looks
        mode: "background"
        targetName: "Files"
        headline: "Ready"
        activityShown: true
        activityExpanded: true
        activity: scene.usage
        cards: [scene.threeCards[2]]
    }

    // 5. Settings
    SettingsWindow {
        visible: scene.name === "settings" && scene.glassShown
        x: (parent.width - width) / 2
        y: 50
        width: 560
        height: parent.height - 110
        theme: looks
        scrolling: true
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
                openai_key_saved: false,
                openai_key_extra: true,
                local: {
                    vendors: ["ollama", "lmstudio", "vllm", "openai-compatible"],
                    vendor: "ollama",
                    address: "http://127.0.0.1:11434",
                    allow_cleartext: false,
                    warning: "",
                    cleartext: false
                },
                pointer: {
                    mode: "auto",
                    fixed: -1,
                    servers: [],
                    status: "Auto uses the fastest pointer that answers",
                    testing: false,
                    results: [],
                    note: "Works in Private mode. Frames of the chosen app go to this server."
                },
                engines: {
                    dexter: {
                        installed: false,
                        size: "Downloads about 5.1 GB: the model 4.5 GB and PyTorch for the processor (CPU) about 600 MB.",
                        job: {
                            running: false,
                            step: "",
                            fraction: -1
                        },
                        status: "",
                        too_slow: false,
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
                            running: false,
                            step: "",
                            fraction: -1
                        },
                        in_use: true,
                        message: ""
                    }
                },
                mcp: {
                    on: true,
                    starting: false,
                    running: true,
                    url: "http://127.0.0.1:8766/mcp",
                    error: "",
                    token_saved: true
                },
                speak_replies: false,
                ptt_key: "Ctrl+Space",
                look: "FollowSystem",
                confirm_countdown_s: 10,
                confirmations: true,
                hard_blocks: true,
                offline_check: false,
                start_at_login: true,
                drive_consent: false,
                drive_platform: false,
                banner: "",
                message: "",
                keyring_error: ""
            })
    }

    // 6. Both looks
    Item {
        anchors.fill: parent
        visible: scene.name === "looks" && scene.glassShown

        Popover {
            x: 220
            y: 120
            width: 380
            height: implicitHeight
            theme: liquid
            mode: "background"
            targetName: "Files"
            headline: "Waiting for you"
            headlineTone: "approval"
            cards: scene.threeCards
        }
        Popover {
            x: 1000
            y: 120
            width: 380
            height: implicitHeight
            theme: smoked
            mode: "background"
            targetName: "Files"
            headline: "Waiting for you"
            headlineTone: "approval"
            cards: scene.threeCards
        }
    }
    Text {
        visible: scene.name === "looks"
        x: 220
        y: 50
        text: "Liquid Glass"
        color: "#15161c"
        font.pixelSize: 30
        font.weight: Font.Bold
    }
    Text {
        visible: scene.name === "looks"
        x: 1000
        y: 50
        text: "Smoked glass"
        color: "#f4f4f7"
        font.pixelSize: 30
        font.weight: Font.Bold
    }

    // 7. How it works
    component Card: Rectangle {
        id: card
        property string title
        property string body
        property string big
        property bool strong: false
        radius: 22
        color: scene.dark ? (strong ? "#2b2440" : "#1e1f27") : (strong ? "#f3eefe" : "#ffffff")
        border.width: 1
        border.color: scene.dark ? (strong ? "#5b4a93" : "#33353f") : (strong ? "#cdbaf9" : "#e4e4ea")

        Column {
            x: 26
            y: 22
            width: parent.width - 52
            spacing: 8

            Text {
                width: parent.width
                text: card.title
                color: scene.ink
                font.pixelSize: 21
                font.weight: Font.Bold
                wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: card.body
                color: scene.soft
                font.pixelSize: 16
                lineHeight: 1.3
                wrapMode: Text.WordWrap
            }
            Text {
                visible: card.big !== ""
                width: parent.width
                text: card.big
                color: scene.violet
                font.pixelSize: 17
                font.weight: Font.Bold
                wrapMode: Text.WordWrap
            }
        }
    }
    component Arrow: Shape {
        id: arrow
        property point from
        property point to
        preferredRendererType: Shape.CurveRenderer

        ShapePath {
            strokeColor: scene.violet
            strokeWidth: 2.4
            fillColor: "transparent"
            capStyle: ShapePath.RoundCap
            startX: arrow.from.x
            startY: arrow.from.y

            PathCubic {
                control1X: (arrow.from.x + arrow.to.x) / 2
                control1Y: arrow.from.y
                control2X: (arrow.from.x + arrow.to.x) / 2
                control2Y: arrow.to.y
                x: arrow.to.x
                y: arrow.to.y
            }
        }
        ShapePath {
            strokeColor: scene.violet
            strokeWidth: 2.4
            fillColor: "transparent"
            capStyle: ShapePath.RoundCap
            joinStyle: ShapePath.RoundJoin
            startX: arrow.to.x - 10
            startY: arrow.to.y - 7

            PathLine {
                x: arrow.to.x
                y: arrow.to.y
            }
            PathLine {
                x: arrow.to.x - 10
                y: arrow.to.y + 7
            }
        }
    }
    Item {
        anchors.fill: parent
        visible: scene.name === "how-it-works"

        Title {
            x: 90
            y: 70
            text: "How it works"
            size: 66
        }
        Sub {
            x: 94
            y: 156
            text: "The cheapest route that can do the job goes first. Every route passes the same safety gate."
            font.pixelSize: 24
        }

        Card {
            x: 90
            y: 390
            width: 270
            height: 172
            title: "You ask"
            body: "Type it, or hold Ctrl+Space and say it. Up to three assistants work at once."
        }
        Card {
            x: 470
            y: 250
            width: 470
            height: 154
            strong: true
            title: "Instant commands and workflows"
            body: "Scroll, open an app, type, simple sums, or steps you saved."
            big: "No planner call"
        }
        Card {
            x: 470
            y: 428
            width: 470
            height: 140
            title: "Your model"
            body: "OpenAI, Anthropic, Gemini, OpenRouter, or a model on your own machine. It writes one command per line."
        }
        Card {
            x: 470
            y: 606
            width: 470
            height: 140
            title: "Local pointer (optional)"
            body: "Dexter-1 or a small vision model finds the button on your own hardware, so the big model does not have to."
        }
        Card {
            x: 1050
            y: 370
            width: 210
            height: 230
            title: "Safety gate"
            body: "Rules and a risk check. Deleting, sending and paying wait for your yes. No answer means no."
        }
        Card {
            x: 1340
            y: 390
            width: 190
            height: 172
            title: "Your apps"
            body: "One assistant holds the mouse at a time."
        }
        Arrow {
            from: Qt.point(362, 470)
            to: Qt.point(466, 327)
        }
        Arrow {
            from: Qt.point(362, 485)
            to: Qt.point(466, 505)
        }
        Arrow {
            from: Qt.point(942, 327)
            to: Qt.point(1046, 430)
        }
        Arrow {
            from: Qt.point(942, 505)
            to: Qt.point(1046, 485)
        }
        Arrow {
            from: Qt.point(942, 683)
            to: Qt.point(1046, 545)
        }
        // The model hands the pointer its instruction.
        Shape {
            ShapePath {
                strokeColor: scene.violet
                strokeWidth: 2.4
                fillColor: "transparent"
                capStyle: ShapePath.RoundCap
                joinStyle: ShapePath.RoundJoin
                startX: 705
                startY: 571

                PathLine {
                    x: 705
                    y: 602
                }
                PathMove {
                    x: 698
                    y: 592
                }
                PathLine {
                    x: 705
                    y: 602
                }
                PathLine {
                    x: 712
                    y: 592
                }
            }
        }
        Arrow {
            from: Qt.point(1262, 485)
            to: Qt.point(1336, 485)
        }
        Sub {
            x: 94
            y: 784
            text: "Super+Esc (Win+Esc on Windows) stops everything, at any time."
            font.pixelSize: 20
        }
    }
}
