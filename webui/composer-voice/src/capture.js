const kinds = [
    ["audio/webm;codecs=opus", "webm"], ["audio/mp4", "mp4"], ["audio/webm", "webm"],
];

function format() {
    if (!globalThis.MediaRecorder || !navigator.mediaDevices?.getUserMedia) return null;
    return kinds.find(([mime]) => MediaRecorder.isTypeSupported(mime));
}

function recognition() {
    return globalThis.SpeechRecognition || globalThis.webkitSpeechRecognition;
}

export function isAvailable(server) {
    return globalThis.isSecureContext && (server ? !!format() : !!recognition());
}

function errorCode(error) {
    if (["not-allowed", "service-not-allowed", "NotAllowedError", "SecurityError"].includes(error)) return "denied";
    if (["audio-capture", "NotFoundError", "NotReadableError"].includes(error)) return "microphone";
    if (error === "no-speech") return "empty";
    return "failed";
}

function nativeCapture(emit, lifecycle) {
    const Recognizer = recognition();
    const engine = new Recognizer();
    engine.lang = navigator.languages?.[0] || navigator.language || "en";
    engine.interimResults = true;
    engine.continuous = true;
    let final = "";
    engine.onstart = () => emit("listening");
    engine.onresult = event => {
        const results = Array.from(event.results);
        final = results.filter(part => part.isFinal).map(part => part[0].transcript.trim()).join(" ");
        const interim = results.filter(part => !part.isFinal).map(part => part[0].transcript.trim()).join(" ");
        if (new TextEncoder().encode(final + interim).length > 32768) { emit("error", "large"); return; }
        emit("preview", [final, interim].filter(Boolean).join(" "));
    };
    engine.onerror = event => emit("error", errorCode(event.error));
    engine.onend = () => emit("text", final);
    lifecycle.stop = () => engine.stop();
    lifecycle.release = () => {
        engine.onstart = engine.onresult = engine.onend = engine.onerror = null;
        try { engine.abort(); } catch { /* Already stopped. */ }
    };
    engine.start();
}

async function recorderCapture(emit, lifecycle) {
    const [mime, kind] = format();
    const stream = await navigator.mediaDevices.getUserMedia({audio:true});
    const releaseTracks = () => stream.getTracks().forEach(track => track.stop());
    if (lifecycle.closed) { releaseTracks(); return; }
    lifecycle.release = releaseTracks;
    const recorder = new MediaRecorder(stream, {mimeType:mime, audioBitsPerSecond:32000});
    const chunks = [];
    let size = 0;
    recorder.onerror = () => emit("error", "microphone");
    recorder.ondataavailable = event => {
        size += event.data.size;
        if (size > 1048576) { emit("error", "large"); return; }
        if (event.data.size) chunks.push(event.data);
    };
    recorder.onstop = async () => {
        releaseTracks();
        if (!size) { emit("error", "empty"); return; }
        const reader = new FileReader();
        reader.onerror = () => emit("error", "failed");
        reader.onload = () => emit(kind, reader.result.slice(reader.result.indexOf(",") + 1));
        reader.readAsDataURL(new Blob(chunks, {type:mime}));
    };
    lifecycle.stop = () => { if (recorder.state !== "inactive") recorder.stop(); };
    lifecycle.release = () => {
        recorder.ondataavailable = recorder.onstop = recorder.onerror = null;
        lifecycle.stop();
        releaseTracks();
    };
    recorder.start(1000);
    emit("listening");
}

export function start(server, callback) {
    let timeout, endTimeout;
    const lifecycle = {closed:false, stop:() => {}, release:() => {}};
    const cancel = () => {
        if (lifecycle.closed) return;
        lifecycle.closed = true;
        clearTimeout(timeout); clearTimeout(endTimeout);
        document.removeEventListener("visibilitychange", visibility);
        window.removeEventListener("pagehide", hidden);
        lifecycle.release();
    };
    function emit(kind, value = "") {
        if (lifecycle.closed) return;
        if (["text", "webm", "mp4", "error"].includes(kind)) cancel();
        callback(kind, value);
    }
    const stop = () => {
        if (lifecycle.closed) return;
        clearTimeout(timeout);
        emit("finishing");
        try { lifecycle.stop(); } catch { emit("error", "failed"); }
        clearTimeout(endTimeout);
        endTimeout = setTimeout(() => emit("error", "failed"), 8000);
    };
    const hidden = () => emit("error", "hidden");
    const visibility = () => { if (document.hidden) hidden(); };
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", hidden);
    timeout = setTimeout(stop, 60000);
    try {
        if (server) recorderCapture(emit, lifecycle).catch(err => emit("error", errorCode(err.name)));
        else nativeCapture(emit, lifecycle);
    } catch (err) { emit("error", errorCode(err.name)); }
    return {stop, cancel};
}
