const RECORDER_KINDS = [
    ["audio/webm;codecs=opus", "webm"],
    ["audio/mp4", "mp4"],
    ["audio/webm", "webm"],
];
const MAX_CLIP_BYTES = 1048576;
const MAX_CLIP_MS = 60000;
const MAX_TRANSCRIPT_BYTES = 32768;
const POLL_MS = 40;
const PRE_TRIGGER_RATIO = 0.65;
const PRE_TRIGGER_DROP_MS = 260;
const BARGE_IN_MS = 220;

function pickFormat() {
    if (!globalThis.MediaRecorder || !navigator.mediaDevices?.getUserMedia) return null;
    return RECORDER_KINDS.find(([mime]) => MediaRecorder.isTypeSupported(mime)) || null;
}

function recognitionCtor() {
    return globalThis.SpeechRecognition || globalThis.webkitSpeechRecognition || null;
}

function audioContextCtor() {
    return globalThis.AudioContext || globalThis.webkitAudioContext || null;
}

export function isConversationAvailable(serverStt) {
    return !!globalThis.isSecureContext && (serverStt ? !!pickFormat() : !!recognitionCtor());
}

export function isBrowserTtsAvailable() {
    return !!globalThis.speechSynthesis;
}

export function listBrowserVoices() {
    if (!globalThis.speechSynthesis?.getVoices) return "[]";
    try {
        const list = globalThis.speechSynthesis
            .getVoices()
            .filter(v => v && v.voiceURI)
            .slice(0, 64)
            .map(v => ({
                uri: String(v.voiceURI),
                name: String(v.name || v.voiceURI),
                lang: String(v.lang || ""),
            }));
        return JSON.stringify(list);
    } catch {
        return "[]";
    }
}

export function subscribeBrowserVoices(callback) {
    let closed = false;
    const emitVoices = () => {
        if (closed) return;
        callback(listBrowserVoices());
    };
    const synth = globalThis.speechSynthesis;
    if (synth?.addEventListener) {
        synth.addEventListener("voiceschanged", emitVoices);
    } else if (synth && "onvoiceschanged" in synth) {
        synth.onvoiceschanged = emitVoices;
    }
    emitVoices();
    return {
        destroy() {
            if (closed) return;
            closed = true;
            if (synth?.removeEventListener) {
                synth.removeEventListener("voiceschanged", emitVoices);
            } else if (synth && synth.onvoiceschanged === emitVoices) {
                synth.onvoiceschanged = null;
            }
        },
    };
}

function errorCode(name) {
    if (["not-allowed", "service-not-allowed", "NotAllowedError", "SecurityError"].includes(name)) return "denied";
    if (["audio-capture", "NotFoundError", "NotReadableError"].includes(name)) return "microphone";
    return "failed";
}

function rmsFromAnalyser(analyser, buf) {
    if (!analyser || !buf) return 0;
    analyser.getFloatTimeDomainData(buf);
    let sum = 0;
    for (let i = 0; i < buf.length; i++) {
        sum += buf[i] * buf[i];
    }
    return Math.sqrt(sum / buf.length);
}

function isSpaceBlocked(target) {
    if (!target || typeof target.closest !== "function") return false;
    return !!target.closest(
        "input, textarea, select, [contenteditable=''], [contenteditable='true'], [contenteditable='plaintext-only'], button, a, summary, .terminal, .terminal-dock, .terminal-view, .xterm",
    );
}

function isInsideOpenPopover(target) {
    if (!target || typeof target.closest !== "function") return false;
    try {
        return !!target.closest(":popover-open");
    } catch {
        return false;
    }
}

export function createEngine(configJson, callback) {
    let config = JSON.parse(configJson);
    let closed = false;
    let mode = config.pushToTalk ? "ptt_idle" : "listening";
    let audioCtx = null;
    let micStream = null;
    let micAnalyser = null;
    let micBuf = null;
    let playbackAnalyser = null;
    let playbackBuf = null;
    let pollTimer = null;
    let recorder = null;
    let recorderState = null;
    let speechRec = null;
    let speechSilenceTimer = null;
    let speechRestartTimer = null;
    let speechFinal = "";
    let speechInterim = "";
    let speechActive = false;
    let auxMicFailed = false;
    let bargeInMs = 0;
    let activeSource = null;
    let activeAudioEl = null;
    let activeBlobUrl = null;
    let activeUtterance = null;
    let playbackToken = 0;
    let spacePttActive = false;

    function emit(kind, value = "") {
        if (closed) return;
        callback(kind, String(value));
    }

    function ensureAudioContext() {
        const Ctor = audioContextCtor();
        if (!Ctor) return null;
        if (!audioCtx) {
            audioCtx = new Ctor();
            playbackAnalyser = audioCtx.createAnalyser();
            playbackAnalyser.fftSize = 1024;
            playbackBuf = new Float32Array(playbackAnalyser.fftSize);
            playbackAnalyser.connect(audioCtx.destination);
        }
        if (audioCtx.state === "suspended") {
            audioCtx.resume().catch(() => {});
        }
        return audioCtx;
    }

    function releaseAuxMic() {
        if (micStream) {
            micStream.getTracks().forEach(t => {
                try { t.stop(); } catch {}
            });
            micStream = null;
        }
        micAnalyser = null;
        micBuf = null;
    }

    function stopRecorder(discard) {
        const rec = recorder;
        const st = recorderState;
        recorder = null;
        recorderState = null;
        if (st) st.discard = discard;
        if (rec && rec.state !== "inactive") {
            try { rec.stop(); } catch {}
        }
    }

    function startRecorder(isPtt) {
        if (closed || !micStream || recorder) return;
        const fmt = pickFormat();
        if (!fmt) {
            emit("error", "unsupported");
            return;
        }
        const [mime, kind] = fmt;
        const chunks = [];
        const st = {
            mime,
            kind,
            chunks,
            bytes: 0,
            startedAt: Date.now(),
            lastVoiceAt: Date.now(),
            aboveConfirmMs: 0,
            confirmed: isPtt,
            isPtt,
            discard: false,
        };
        let rec;
        try {
            rec = new MediaRecorder(micStream, { mimeType: mime, audioBitsPerSecond: 32000 });
        } catch {
            emit("error", "microphone");
            return;
        }
        recorder = rec;
        recorderState = st;
        rec.onerror = () => {
            if (recorder === rec) {
                recorder = null;
                recorderState = null;
            }
            emit("error", "microphone");
        };
        rec.ondataavailable = e => {
            if (e.data && e.data.size > 0) {
                st.bytes += e.data.size;
                if (st.bytes <= MAX_CLIP_BYTES) {
                    st.chunks.push(e.data);
                } else if (rec.state !== "inactive") {
                    try { rec.stop(); } catch {}
                }
            }
        };
        rec.onstop = () => {
            if (recorder === rec) {
                recorder = null;
                recorderState = null;
            }
            if (closed || st.discard || !st.confirmed || st.chunks.length === 0 || st.bytes === 0) {
                if (!closed && !st.discard) emit("speech_discarded");
                return;
            }
            const reader = new FileReader();
            reader.onerror = () => emit("error", "failed");
            reader.onload = () => {
                const res = String(reader.result || "");
                const idx = res.indexOf(",");
                if (idx < 0) {
                    emit("error", "failed");
                    return;
                }
                emit(st.kind === "webm" ? "clip_webm" : "clip_mp4", res.slice(idx + 1));
            };
            reader.readAsDataURL(new Blob(st.chunks, { type: st.mime }));
        };
        try {
            rec.start(250);
            if (isPtt) emit("speech_started");
        } catch {
            recorder = null;
            recorderState = null;
            emit("error", "microphone");
        }
    }

    function stopBrowserRecognition(commit) {
        clearTimeout(speechSilenceTimer);
        speechSilenceTimer = null;
        clearTimeout(speechRestartTimer);
        speechRestartTimer = null;
        const rec = speechRec;
        speechRec = null;
        const combined = [speechFinal, speechInterim].filter(Boolean).join(" ").trim();
        speechFinal = "";
        speechInterim = "";
        const wasActive = speechActive;
        speechActive = false;
        if (rec) {
            rec.onstart = rec.onresult = rec.onerror = rec.onend = null;
            try { rec.abort(); } catch {}
        }
        if (commit && combined) {
            emit("transcript", combined);
        } else if (commit && wasActive) {
            emit("speech_discarded");
        }
    }

    function startBrowserRecognition(isPtt) {
        if (closed || speechRec) return;
        const Ctor = recognitionCtor();
        if (!Ctor) {
            emit("error", "unsupported");
            return;
        }
        const rec = new Ctor();
        rec.lang = navigator.languages?.[0] || navigator.language || "en";
        rec.interimResults = true;
        rec.continuous = true;
        speechRec = rec;
        speechFinal = "";
        speechInterim = "";
        speechActive = isPtt;
        rec.onstart = () => {
            if (isPtt) emit("speech_started");
        };
        rec.onresult = e => {
            if (closed || speechRec !== rec) return;
            const parts = Array.from(e.results || []);
            speechFinal = parts
                .filter(p => p?.isFinal)
                .map(p => p?.[0]?.transcript?.trim() || "")
                .filter(Boolean)
                .join(" ");
            speechInterim = parts
                .filter(p => p && !p.isFinal)
                .map(p => p?.[0]?.transcript?.trim() || "")
                .filter(Boolean)
                .join(" ");
            const preview = [speechFinal, speechInterim].filter(Boolean).join(" ").trim();
            if (new TextEncoder().encode(preview).length > MAX_TRANSCRIPT_BYTES) {
                stopBrowserRecognition(true);
                return;
            }
            if (preview) {
                if (!speechActive) {
                    speechActive = true;
                    emit("speech_started");
                }
                emit("interim", preview);
                if (!isPtt) {
                    clearTimeout(speechSilenceTimer);
                    speechSilenceTimer = setTimeout(() => {
                        if (speechRec === rec) stopBrowserRecognition(true);
                    }, config.silenceTimeoutMs);
                }
            }
        };
        rec.onerror = e => {
            if (closed || speechRec !== rec) return;
            const err = e.error;
            if (err === "no-speech" || err === "aborted") return;
            // Graceful degradation if concurrent auxiliary getUserMedia conflicts with SpeechRecognition.
            if (err === "audio-capture" && micStream && !auxMicFailed) {
                auxMicFailed = true;
                releaseAuxMic();
                stopBrowserRecognition(false);
                if (mode === "listening" && !config.pushToTalk) startBrowserRecognition(false);
                return;
            }
            stopBrowserRecognition(false);
            emit("error", errorCode(err));
        };
        rec.onend = () => {
            if (closed || speechRec !== rec) return;
            const hasText = !!(speechFinal || speechInterim).trim();
            if (hasText) {
                stopBrowserRecognition(true);
            } else {
                speechRec = null;
                speechActive = false;
                if (mode === "listening" && !config.pushToTalk) {
                    clearTimeout(speechRestartTimer);
                    speechRestartTimer = setTimeout(() => {
                        speechRestartTimer = null;
                        if (!closed && mode === "listening" && !config.pushToTalk && !speechRec) {
                            startBrowserRecognition(false);
                        }
                    }, 200);
                }
            }
        };
        try {
            rec.start();
        } catch (err) {
            speechRec = null;
            emit("error", errorCode(err?.name));
        }
    }

    function stopPlaybackInternal() {
        playbackToken++;
        if (activeSource) {
            activeSource.onended = null;
            try { activeSource.stop(); } catch {}
            try { activeSource.disconnect(); } catch {}
            activeSource = null;
        }
        if (activeAudioEl) {
            activeAudioEl.onended = activeAudioEl.onerror = null;
            try { activeAudioEl.pause(); } catch {}
            activeAudioEl.src = "";
            activeAudioEl = null;
        }
        if (activeBlobUrl) {
            try { URL.revokeObjectURL(activeBlobUrl); } catch {}
            activeBlobUrl = null;
        }
        if (activeUtterance) {
            activeUtterance.onend = activeUtterance.onerror = null;
            activeUtterance = null;
        }
        if (globalThis.speechSynthesis) {
            try { globalThis.speechSynthesis.cancel(); } catch {}
        }
    }

    function playAudioBytes(playbackGen, mimeType, bytes) {
        stopPlaybackInternal();
        const token = playbackToken;
        const ctx = ensureAudioContext();
        const fallbackPlay = () => {
            if (closed || token !== playbackToken) return;
            try {
                const blob = new Blob([bytes], { type: mimeType || "audio/mpeg" });
                const url = URL.createObjectURL(blob);
                activeBlobUrl = url;
                const audio = new Audio(url);
                activeAudioEl = audio;
                const cleanupUrl = () => {
                    if (activeBlobUrl === url) {
                        URL.revokeObjectURL(url);
                        activeBlobUrl = null;
                    }
                };
                audio.onended = () => {
                    cleanupUrl();
                    activeAudioEl = null;
                    if (!closed && token === playbackToken) emit("playback_ended", playbackGen);
                };
                audio.onerror = () => {
                    cleanupUrl();
                    activeAudioEl = null;
                    if (!closed && token === playbackToken) {
                        emit("playback_error", `${playbackGen}|Audio playback failed.`);
                    }
                };
                audio.play().catch(() => {
                    cleanupUrl();
                    activeAudioEl = null;
                    if (!closed && token === playbackToken) {
                        emit("playback_error", `${playbackGen}|Audio playback was blocked by the browser.`);
                    }
                });
            } catch {
                if (!closed && token === playbackToken) {
                    emit("playback_error", `${playbackGen}|Audio playback failed.`);
                }
            }
        };

        if (!ctx) {
            fallbackPlay();
            return;
        }
        (async () => {
            if (ctx.state === "suspended") {
                try {
                    await ctx.resume();
                } catch {}
            }
            if (closed || token !== playbackToken) return;
            if (ctx.state !== "running") {
                fallbackPlay();
                return;
            }
            try {
                const copy = bytes.slice().buffer;
                const buffer = await ctx.decodeAudioData(copy);
                if (closed || token !== playbackToken) return;
                const source = ctx.createBufferSource();
                source.buffer = buffer;
                source.connect(playbackAnalyser || ctx.destination);
                activeSource = source;
                source.onended = () => {
                    if (activeSource === source) activeSource = null;
                    if (!closed && token === playbackToken) emit("playback_ended", playbackGen);
                };
                source.start(0);
            } catch {
                fallbackPlay();
            }
        })();
    }

    function speakBrowser(playbackGen, text, voiceUri, speed) {
        stopPlaybackInternal();
        const token = playbackToken;
        if (!globalThis.speechSynthesis || !globalThis.SpeechSynthesisUtterance) {
            emit("playback_error", `${playbackGen}|Browser speech synthesis is unavailable.`);
            return;
        }
        const utter = new SpeechSynthesisUtterance(text);
        utter.rate = Math.max(0.75, Math.min(2.0, Number(speed) || 1.0));
        if (voiceUri) {
            const found = globalThis.speechSynthesis.getVoices().find(v => v.voiceURI === voiceUri);
            if (found) utter.voice = found;
        }
        // Retain utterance reference on engine state to avoid Chromium GC dropping onend callbacks.
        activeUtterance = utter;
        utter.onend = () => {
            if (activeUtterance === utter) activeUtterance = null;
            if (!closed && token === playbackToken) emit("playback_ended", playbackGen);
        };
        utter.onerror = () => {
            if (activeUtterance === utter) activeUtterance = null;
            if (closed || token !== playbackToken) return;
            emit("playback_error", `${playbackGen}|Browser speech synthesis failed.`);
        };
        try {
            globalThis.speechSynthesis.speak(utter);
        } catch {
            if (activeUtterance === utter) activeUtterance = null;
            emit("playback_error", `${playbackGen}|Browser speech synthesis failed.`);
        }
    }

    function tick() {
        if (closed) return;
        const micRms = micAnalyser ? rmsFromAnalyser(micAnalyser, micBuf) : 0;
        const playRms = playbackAnalyser && activeSource ? rmsFromAnalyser(playbackAnalyser, playbackBuf) : 0;
        const level = mode === "speaking" ? Math.min(1, playRms * 5.0) : Math.min(1, micRms * 6.5);
        emit("level", level.toFixed(3));

        const now = Date.now();
        if (mode === "speaking" && micAnalyser && !config.pushToTalk) {
            const bargeThreshold = Math.max(config.vadThreshold * 1.8, 0.08);
            if (micRms >= bargeThreshold) {
                bargeInMs += POLL_MS;
                if (bargeInMs >= BARGE_IN_MS) {
                    bargeInMs = 0;
                    stopPlaybackInternal();
                    emit("barge_in");
                }
            } else {
                bargeInMs = 0;
            }
            return;
        }
        bargeInMs = 0;

        if (!config.serverStt || mode !== "listening" || config.pushToTalk) return;
        const preTrigger = config.vadThreshold * PRE_TRIGGER_RATIO;
        if (!recorder) {
            if (micRms >= preTrigger) startRecorder(false);
            return;
        }
        const st = recorderState;
        if (!st || st.isPtt) return;
        if (!st.confirmed) {
            if (micRms >= config.vadThreshold) {
                st.aboveConfirmMs += POLL_MS;
                st.lastVoiceAt = now;
                if (st.aboveConfirmMs >= config.minSpeechMs) {
                    st.confirmed = true;
                    emit("speech_started");
                }
            } else {
                st.aboveConfirmMs = 0;
                if (
                    now - st.lastVoiceAt >= PRE_TRIGGER_DROP_MS ||
                    now - st.startedAt >= config.minSpeechMs + 1000
                ) {
                    stopRecorder(true);
                    emit("speech_discarded");
                }
            }
        } else {
            if (micRms >= config.vadThreshold * 0.75) {
                st.lastVoiceAt = now;
            }
            if (now - st.lastVoiceAt >= config.silenceTimeoutMs || now - st.startedAt >= MAX_CLIP_MS) {
                stopRecorder(false);
            }
        }
    }

    async function initMic(required) {
        if (!navigator.mediaDevices?.getUserMedia) {
            if (required) emit("error", "unsupported");
            return;
        }
        try {
            const stream = await navigator.mediaDevices.getUserMedia({
                audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
            });
            if (closed) {
                stream.getTracks().forEach(t => t.stop());
                return;
            }
            micStream = stream;
            const ctx = ensureAudioContext();
            if (ctx) {
                const src = ctx.createMediaStreamSource(stream);
                micAnalyser = ctx.createAnalyser();
                micAnalyser.fftSize = 1024;
                micBuf = new Float32Array(micAnalyser.fftSize);
                src.connect(micAnalyser);
            }
            if (required) emit("ready");
        } catch (err) {
            if (required) {
                emit("error", errorCode(err?.name));
            } else {
                auxMicFailed = true;
            }
        }
    }

    function cancelCapture() {
        if (closed) return;
        stopRecorder(true);
        stopBrowserRecognition(false);
    }

    function setMode(nextMode) {
        if (closed) return;
        mode = nextMode;
        bargeInMs = 0;
        if (config.serverStt) {
            if (nextMode !== "listening" && nextMode !== "ptt_idle" && recorder) {
                stopRecorder(true);
            }
        } else {
            if (nextMode === "listening" && !config.pushToTalk) {
                startBrowserRecognition(false);
            } else {
                stopBrowserRecognition(false);
            }
        }
    }

    function startPtt() {
        if (closed) return;
        ensureAudioContext();
        if (config.serverStt) {
            stopRecorder(true);
            startRecorder(true);
        } else {
            stopBrowserRecognition(false);
            startBrowserRecognition(true);
        }
    }

    function commitPtt() {
        if (closed) return;
        if (config.serverStt) {
            stopRecorder(false);
        } else {
            stopBrowserRecognition(true);
        }
    }

    function updateConfig(nextJson) {
        if (closed) return;
        config = JSON.parse(nextJson);
    }

    const onHidden = () => {
        if (closed) return;
        stopPlaybackInternal();
        stopRecorder(true);
        stopBrowserRecognition(false);
        releaseAuxMic();
        emit("error", "hidden");
    };
    const onVisibility = () => {
        if (document.hidden) onHidden();
    };
    const onKeyDown = e => {
        if (closed || e.ctrlKey || e.metaKey || e.altKey) return;
        if (e.code === "Escape") {
            const bar = document.getElementById("voice-conversation-bar");
            const active = document.activeElement;
            if (bar && active && bar.contains(active) && !isInsideOpenPopover(active)) {
                e.preventDefault();
                emit("key_stop");
            }
            return;
        }
        if (e.code === "Space" && !e.repeat && !isSpaceBlocked(e.target)) {
            if (mode === "speaking" || mode === "paused") {
                e.preventDefault();
                emit("key_interrupt");
            } else if (config.pushToTalk && mode === "ptt_idle") {
                e.preventDefault();
                spacePttActive = true;
                emit("key_ptt_down");
            }
        }
    };
    const onKeyUp = e => {
        if (closed) return;
        if (e.code === "Space" && spacePttActive) {
            e.preventDefault();
            spacePttActive = false;
            emit("key_ptt_up");
        }
    };

    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", onHidden);
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("keyup", onKeyUp);

    ensureAudioContext();
    pollTimer = setInterval(tick, POLL_MS);
    if (config.serverStt) {
        initMic(true);
    } else {
        emit("ready");
        if (mode === "listening") startBrowserRecognition(false);
        // Best-effort auxiliary mic for level meter and barge-in during browser STT.
        initMic(false);
    }

    function destroy() {
        if (closed) return;
        closed = true;
        clearInterval(pollTimer);
        clearTimeout(speechSilenceTimer);
        clearTimeout(speechRestartTimer);
        document.removeEventListener("visibilitychange", onVisibility);
        window.removeEventListener("pagehide", onHidden);
        document.removeEventListener("keydown", onKeyDown);
        document.removeEventListener("keyup", onKeyUp);
        stopPlaybackInternal();
        stopRecorder(true);
        stopBrowserRecognition(false);
        releaseAuxMic();
        if (audioCtx) {
            try { audioCtx.close(); } catch {}
            audioCtx = null;
        }
    }

    return {
        updateConfig,
        cancelCapture,
        setMode,
        startPtt,
        commitPtt,
        playAudioBytes,
        speakBrowser,
        stopPlayback: stopPlaybackInternal,
        destroy,
    };
}
