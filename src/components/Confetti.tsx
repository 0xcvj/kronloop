import confetti from "canvas-confetti";

const KEY = "relay.firstSuccess";

export function fireFirstSuccess() {
  if (localStorage.getItem(KEY)) return;
  localStorage.setItem(KEY, "1");
  confetti({ particleCount: 80, spread: 70, origin: { y: 0.3 } });
}
