"use strict";
/* The sky the app is drawn on. It runs in <head>, before the first paint, so a chosen sky never flashes.
   Colors live in ui_v2.html: here there is only which one, and the shapes that are drawn with them. */
const SKIES = ["cyanotype", "daylight", "brass"];
const SKY_KEY = "orqSky";
function currentSky() {
  let sky = null;
  try { sky = JSON.parse(localStorage.getItem(SKY_KEY)); } catch (e) { /* unreadable: the default sky */ }
  return SKIES.includes(sky) ? sky : SKIES[0];
}
function showSky(sky) { document.documentElement.setAttribute("data-sky", sky); }
function chooseSky(sky) {
  if (!SKIES.includes(sky)) return;
  try { localStorage.setItem(SKY_KEY, JSON.stringify(sky)); } catch (e) { /* browser storage quota */ }
  showSky(sky);
}
showSky(currentSky());

/* The same name always gives the same numbers: a project keeps its constellation on every computer. */
function seeded(name) {
  let h = 2166136261;
  for (const c of String(name)) h = Math.imul(h ^ c.codePointAt(0), 16777619) >>> 0;
  return () => { h = (h + 0x6d2b79f5) >>> 0; let t = Math.imul(h ^ (h >>> 15), 1 | h); t ^= t + Math.imul(t ^ (t >>> 7), 61 | t);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}
/* Five to seven stars that never touch, inside a 24-unit square, joined each to the nearest one already drawn. */
function constellation(name) {
  const random = seeded(name), stars = [], want = 5 + Math.floor(random() * 3), links = [];
  for (let i = 0; stars.length < want && i < 300; i++) {
    const s = { x: 2.5 + random() * 19, y: 2.5 + random() * 19 };
    if (stars.every(o => Math.hypot(o.x - s.x, o.y - s.y) > 6)) stars.push(s);
  }
  stars.sort((a, b) => a.x - b.x);
  for (let i = 1; i < stars.length; i++) {
    let near = 0;
    for (let j = 1; j < i; j++) if (Math.hypot(stars[j].x - stars[i].x, stars[j].y - stars[i].y)
      < Math.hypot(stars[near].x - stars[i].x, stars[near].y - stars[i].y)) near = j;
    links.push([near, i]);
  }
  const alpha = Math.floor(random() * stars.length);        // one star shines more than the rest
  stars.forEach((s, i) => { s.r = i === alpha ? 2.5 : 1.25 + random() * .5; });
  return { stars, links };
}
