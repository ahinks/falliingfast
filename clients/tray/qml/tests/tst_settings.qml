// The Settings window: what it shows for the view the app sends, and what it
// asks for. It decides nothing: every change is a signal.
import QtQuick
import QtTest
import ".."

Item {
    id: root
    width: 600
    // The whole window at its full height, so every button can be clicked.
    height: 3000

    Theme {
        id: looks
    }

    function sample() {
        return {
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
            provider: "OpenRouter",
            model: "",
            default_model: "google/gemini-3.1-flash-lite",
            key_hint: "One key for many models: openrouter.ai/keys",
            needs_key: true,
            key_saved: false,
            openai_key_saved: false,
            openai_key_extra: true,
            local: {
                vendors: ["ollama", "lmstudio", "vllm", "openai-compatible"],
                vendor: "ollama",
                address: "",
                allow_cleartext: false,
                warning: "",
                cleartext: false
            },
            pointer: {
                mode: "auto",
                fixed: -1,
                servers: [],
                status: "Not tested yet.",
                testing: false,
                results: [],
                note: "Works in Private mode. Frames of the chosen app go to this server."
            },
            mcp: {
                on: false,
                starting: false,
                running: false,
                url: "http://127.0.0.1:8766/mcp",
                error: "",
                token_saved: false
            },
            speak_replies: true,
            ptt_key: "Ctrl+Space",
            look: "FollowSystem",
            confirm_countdown_s: 10,
            confirmations: true,
            hard_blocks: true,
            offline_check: false,
            start_at_login: false,
            drive_consent: false,
            drive_platform: true,
            message: "",
            keyring_error: "",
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
                    ollama: false,
                    link: "https://ollama.com/download",
                    missing: "Ollama is not installed. Get it from https://ollama.com/download, then come back here.",
                    job: {
                        running: false,
                        step: "",
                        fraction: -1
                    },
                    in_use: false,
                    message: ""
                }
            }
        };
    }

    SettingsWindow {
        id: window
        theme: looks
        width: 560
        height: implicitHeight
        scrolling: false
        view: root.sample()
    }

    SignalSpy {
        id: changed
        target: window
        signalName: "changed"
    }

    SignalSpy {
        id: keySaved
        target: window
        signalName: "keySaved"
    }

    SignalSpy {
        id: copied
        target: window
        signalName: "copyRequested"
    }

    SignalSpy {
        id: closing
        target: window
        signalName: "closeRequested"
    }

    SignalSpy {
        id: engineInstall
        target: window
        signalName: "engineInstallRequested"
    }

    SignalSpy {
        id: engineCancel
        target: window
        signalName: "engineCancelRequested"
    }

    SignalSpy {
        id: engineRemove
        target: window
        signalName: "engineRemoveRequested"
    }

    SignalSpy {
        id: link
        target: window
        signalName: "linkRequested"
    }

    Component {
        id: signalSpy

        SignalSpy {}
    }

    TestCase {
        name: "Settings"
        when: windowShown

        function init() {
            window.view = root.sample();
            changed.clear();
            keySaved.clear();
            copied.clear();
            closing.clear();
        }

        // A new object each time: a view changed in place and assigned again is no change.
        function show(view) {
            window.view = JSON.parse(JSON.stringify(view));
        }

        function child(name) {
            const item = findChild(window, name);
            verify(item !== null, name + " exists");
            return item;
        }

        function test_local_engines_show_their_size_first_and_can_be_cancelled() {
            engineInstall.clear();
            engineCancel.clear();
            engineRemove.clear();
            link.clear();
            const size = child("dexterSize");
            verify(size.visible, "the size shows before anything downloads");
            verify(size.text.indexOf("5.1 GB") >= 0, size.text);
            mouseClick(child("dexterInstall"));
            compare(engineInstall.count, 1);
            compare(engineInstall.signalArguments[0][0], "dexter");

            let view = root.sample();
            view.engines.dexter.job = {
                running: true,
                step: "Downloading the model",
                fraction: 0.42
            };
            show(view);
            const job = child("dexterJob");
            verify(job.visible);
            verify(!child("dexterInstall").visible, "no second install while one runs");
            mouseClick(findChild(job, "cancel"));
            compare(engineCancel.count, 1);
            compare(engineCancel.signalArguments[0][0], "dexter");

            // Timing the first step ends on its own: no Cancel that does nothing.
            view.engines.dexter.job = {
                running: true,
                step: "Timing one step on this PC",
                fraction: -1,
                cancellable: false
            };
            show(view);
            verify(!findChild(child("dexterJob"), "cancel").visible);

            // Too slow: said plainly, removal offered.
            view = root.sample();
            view.engines.dexter.installed = true;
            view.engines.dexter.too_slow = true;
            view.engines.dexter.status = "This PC is too slow for Dexter-1: one step takes 9.8 s, and it needs under 700 ms. Normal clicking is used. Remove it to free 5.1 GB?";
            show(view);
            verify(child("dexterStatus").text.indexOf("too slow") >= 0);
            verify(!child("dexterSize").visible);
            mouseClick(child("dexterRemove"));
            compare(engineRemove.count, 1);
            compare(engineRemove.signalArguments[0][0], "dexter");
        }

        function test_without_ollama_the_small_model_links_to_its_download() {
            link.clear();
            engineInstall.clear();
            verify(!child("smallInstall").visible, "nothing to download with");
            verify(child("ollamaMissing").text.indexOf("https://ollama.com/download") >= 0);
            mouseClick(child("getOllama"));
            compare(link.count, 1);
            compare(link.signalArguments[0][0], "https://ollama.com/download");

            const view = root.sample();
            view.engines.small.ollama = true;
            view.engines.small.missing = "";
            show(view);
            verify(!child("getOllama").visible);
            verify(child("smallSize").text.indexOf("1.9 GB") >= 0);
            mouseClick(child("smallInstall"));
            compare(engineInstall.count, 1);
            compare(engineInstall.signalArguments[0][0], "small");
        }

        function test_local_hides_the_key_field() {
            verify(child("providerKey").visible, "a provider with a key shows its field");
            const view = root.sample();
            view.provider = "Local";
            view.needs_key = false;
            show(view);
            verify(!child("providerKey").visible, "Local needs no key");
            verify(child("localServer").visible, "its server settings show instead");
        }

        function test_remote_http_shows_the_warning() {
            const view = root.sample();
            view.provider = "Local";
            view.needs_key = false;
            show(view);
            verify(!child("localWarning").visible);
            verify(!child("localCleartext").visible);

            view.local.address = "http://192.168.1.20:11434";
            view.local.warning = "Screenshots would cross your network unencrypted. Use https, an SSH tunnel, or allow it below.";
            view.local.cleartext = true;
            show(view);
            verify(child("localWarning").visible);
            compare(child("localWarning").text, view.local.warning);
            verify(child("localCleartext").visible);
            verify(!child("localCleartext").checked, "off by default");
            mouseClick(child("localCleartext"));
            compare(changed.count, 1);
            compare(changed.signalArguments[0][0], "local.allow_cleartext");
            compare(changed.signalArguments[0][1], "true");
        }

        function test_pointer_copy_names_private_mode() {
            const note = child("pointerNote").text;
            verify(note.indexOf("Private mode") >= 0, note);
            verify(note.indexOf("Frames of the chosen app go to this server") >= 0, note);
        }

        function test_prompts_warn_when_off_and_the_offline_check_says_what_it_costs() {
            show(root.sample());
            verify(!child("confirmationsWarning").visible, "prompts are on by default");
            verify(child("confirmSecondsRow").visible);
            verify(child("offlineCheckNote").text.indexOf("OpenAI gets a screenshot") >= 0);
            let ask = child("confirmations");
            ask.toggled(false);
            compare(changed.signalArguments[0][0], "confirmations");
            compare(changed.signalArguments[0][1], "false");
            child("offlineCheck").toggled(true);
            compare(changed.signalArguments[1][0], "offline_check");
            compare(changed.signalArguments[1][1], "true");
            child("hardBlocks").toggled(false);
            compare(changed.signalArguments[2][0], "hard_blocks");
            compare(changed.signalArguments[2][1], "false");
            const view = root.sample();
            view.hard_blocks = false;
            show(view);
            verify(child("hardBlocksNote").text.indexOf("ask first") >= 0);
            view.confirmations = false;
            view.offline_check = true;
            show(view);
            verify(child("confirmationsWarning").visible);
            verify(child("confirmationsWarning").text.indexOf("without asking") >= 0);
            verify(!child("confirmSecondsRow").visible, "no question, no countdown");
            verify(child("hardBlocksNote").text.indexOf("nothing asks") >= 0, "both off says so");
            verify(child("stopNote").visible, "the stop keys have no switch");
            verify(child("offlineCheckNote").text.indexOf("no screenshot") >= 0);
        }

        function test_drive_consent_can_be_revoked() {
            verify(!child("revokeDrive").visible, "nothing to take back before consent");
            let view = root.sample();
            view.drive_consent = true;
            show(view);
            verify(child("revokeDrive").visible);
            verify(child("driveState").text.indexOf("allowed") >= 0);
            mouseClick(child("revokeDrive"));
            compare(changed.count, 1);
            compare(changed.signalArguments[0][0], "drive_consent");
            compare(changed.signalArguments[0][1], "false");
            view = root.sample();
            show(view);
            verify(!child("revokeDrive").visible, "gone once the consent is");
        }

        function test_auto_status_line_shows_the_chosen_server_and_its_time() {
            const view = root.sample();
            view.pointer.status = "Using home-box, 180 ms per step";
            view.pointer.results = [
                {
                    name: "this PC",
                    text: "9.8 s",
                    ok: true
                },
                {
                    name: "home-box",
                    text: "180 ms",
                    ok: true
                }
            ];
            show(view);
            compare(child("pointerStatus").text, "Using home-box, 180 ms per step");
            compare(findChild(window, "pointerResult").text, "this PC: 9.8 s");
        }

        function test_the_pointer_can_be_chosen_and_tested() {
            const view = root.sample();
            view.pointer.servers = [
                {
                    name: "home-box",
                    url: "wss://home.example/ws",
                    allow_cleartext: false,
                    key_saved: false,
                    warning: "",
                    cleartext: false
                }
            ];
            show(view);
            const tested = signalSpy.createObject(window, {
                target: window,
                signalName: "testRequested"
            });
            mouseClick(child("testPointer"));
            compare(tested.count, 1);
            // The server is a choice next to Auto and Off (and the Flow itself).
            verify(child("pointerChoice").children.length >= 3, "Auto, Off and the server");
        }

        function test_a_key_is_cleared_from_the_field_when_saved() {
            const field = findChild(child("providerKey"), "keyField");
            field.inputItem.forceActiveFocus();
            field.inputItem.text = "sk-or-v1-0123456789abcdef";
            mouseClick(findChild(child("providerKey"), "keySave"));
            compare(keySaved.count, 1);
            compare(keySaved.signalArguments[0][0], "provider");
            compare(keySaved.signalArguments[0][1], "sk-or-v1-0123456789abcdef");
            compare(field.inputItem.text, "", "the key does not stay in the field");
            // The echo is hidden while it is typed.
            compare(field.inputItem.echoMode, TextInput.Password);
        }

        function test_other_ais_copy_buttons_and_the_http_switch() {
            mouseClick(child("copyClaudeCode"));
            mouseClick(child("copyCodex"));
            mouseClick(child("copyCursor"));
            compare(copied.count, 3);
            compare(copied.signalArguments[0][0], "claude-code");
            compare(copied.signalArguments[1][0], "codex");
            compare(copied.signalArguments[2][0], "cursor");
            verify(!child("mcpDetails").visible, "no URL or token buttons while the server is off");
            mouseClick(child("mcpSwitch"));
            compare(changed.signalArguments[0][0], "mcp_http");
            compare(changed.signalArguments[0][1], "true");

            const view = root.sample();
            view.mcp.on = true;
            view.mcp.running = true;
            show(view);
            verify(child("mcpDetails").visible);
            compare(child("mcpUrl").text, "http://127.0.0.1:8766/mcp");
            mouseClick(child("copyHeader"));
            compare(copied.signalArguments[3][0], "mcp-header");
        }

        function test_a_busy_port_shows_its_copy_with_the_switch_off() {
            const view = root.sample();
            view.mcp.error = "Port 8766 is in use by another program.";
            show(view);
            verify(child("mcpError").visible);
            compare(child("mcpError").text, "Port 8766 is in use by another program.");
            verify(!child("mcpSwitch").checked);
        }

        function test_done_and_escape_close_the_window() {
            mouseClick(child("closeSettings"));
            compare(closing.count, 1);
            window.forceActiveFocus();
            keyClick(Qt.Key_Escape);
            compare(closing.count, 2);
        }

        function test_no_em_dash_in_the_copy() {
            const texts = [];
            function walk(item) {
                if ("text" in item && typeof item.text === "string")
                    texts.push(item.text);
                for (let i = 0; i < item.children.length; ++i)
                    walk(item.children[i]);
            }
            const view = root.sample();
            view.mcp.running = true;
            view.drive_consent = true;
            show(view);
            walk(window);
            verify(texts.length > 20);
            for (const t of texts)
                verify(t.indexOf("\u2014") < 0, t);
        }
    }
}
