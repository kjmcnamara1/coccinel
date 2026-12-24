// The about page's ladybug comes to life once the page opens, and again when it is clicked: it scuttles on the spot,
// twitches its antennae and lifts its wing cases a little, then settles back into the still logomark.
(() => {
    const mark = document.getElementById("logomark");
    const svg = mark.querySelector("svg");
    const legs = [...svg.querySelectorAll(".leg")];
    const antennae = [...svg.querySelectorAll(".antenna")];
    const wings = [...svg.querySelectorAll(".wing")];

    const DURATION_MS = 1600;
    // Six steps of the tripod gait, in which the front and back legs of one side swing with the middle leg of the other.
    const STEPS = 6;
    const LEG_SWING_DEGREES = 14;
    const ANTENNA_TWITCH_DEGREES = 10;
    const WING_LIFT_DEGREES = 9;
    // The wing cases hinge at the front of the seam between them.
    const WING_HINGE = "256 170";

    const pivot = element => element.dataset.hip ?? element.dataset.base;

    // Rises from 0 and falls back to 0 over the animation, so every motion starts and ends at the still logomark.
    const envelope = t => Math.sin(Math.PI * t) ** 2;

    function render(t) {
        const strength = envelope(t);
        for (const leg of legs) {
            const angle = Number(leg.dataset.gait) * LEG_SWING_DEGREES * strength * Math.sin(2 * Math.PI * STEPS * t);
            leg.setAttribute("transform", `rotate(${angle} ${pivot(leg)})`);
        }
        for (const antenna of antennae) {
            const angle = Number(antenna.dataset.side) * ANTENNA_TWITCH_DEGREES * strength * Math.sin(2 * Math.PI * 3 * t);
            antenna.setAttribute("transform", `rotate(${angle} ${pivot(antenna)})`);
        }
        // The wing cases lift in the middle of the animation, while the legs are at their busiest.
        const lift = Math.max(0, Math.sin(Math.PI * Math.min(1, Math.max(0, (t - 0.3) / 0.4))));
        for (const wing of wings)
            wing.setAttribute("transform", `rotate(${-Number(wing.dataset.side) * WING_LIFT_DEGREES * lift} ${WING_HINGE})`);
    }

    let running = false;
    let startTime = null;
    function frame(now) {
        startTime ??= now;
        const t = Math.min(1, (now - startTime) / DURATION_MS);
        render(t);
        if (t < 1) {
            requestAnimationFrame(frame);
        } else {
            running = false;
            startTime = null;
        }
    }

    function play() {
        if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
        // A click while the ladybug is already moving lets the current run finish.
        if (running) return;
        running = true;
        requestAnimationFrame(frame);
    }

    mark.addEventListener("click", play);
    play();
})();
