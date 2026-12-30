// Gently vibrates the logomark's four strings once the page opens, and again when clicked, like a strummed F chord.
(() => {
    const mark = document.getElementById("logomark");
    if (!mark) return;
    const svg = mark.querySelector("svg");
    if (!svg) return;
    const strings = [...svg.querySelectorAll(".string")];
    if (strings.length === 0) return;

    const DURATION_MS = 900;
    const AMPLITUDE_PX = 2.6;
    const OSCILLATIONS = 6;

    let running = false;
    let startTime = null;
    function frame(now) {
        startTime ??= now;
        const t = Math.min(1, (now - startTime) / DURATION_MS);
        for (const str of strings) {
            const phase = Number(str.dataset.phase ?? 0);
            const delay = phase * 0.06;
            const local = Math.max(0, Math.min(1, (t - delay) / (1 - delay)));
            const decay = (1 - local) ** 2;
            const dx = AMPLITUDE_PX * decay * Math.sin(2 * Math.PI * OSCILLATIONS * local);
            str.setAttribute("transform", `translate(${dx.toFixed(2)} 0)`);
        }
        if (t < 1) {
            requestAnimationFrame(frame);
        } else {
            for (const str of strings) str.removeAttribute("transform");
            running = false;
            startTime = null;
        }
    }

    function play() {
        if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
        if (running) return;
        running = true;
        requestAnimationFrame(frame);
    }

    mark.addEventListener("click", play);
    play();
})();
