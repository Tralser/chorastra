"""Execute real Synodia frontend JS in Node's vm module with a minimal in-memory DOM stub."""
from __future__ import annotations

import json
import shutil
import subprocess
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _hidden_ids() -> list[str]:
    found: list[str] = []

    class HiddenParser(HTMLParser):
        def handle_starttag(self, _tag, attrs):
            d = dict(attrs)
            if "id" in d and "hidden" in d:
                found.append(d["id"])

    HiddenParser().feed((ROOT / "synodia" / "ui_v2.html").read_text(encoding="utf-8"))
    return found

_DOM_BOOTSTRAP = r"""
const fs = require("fs");
const vm = require("vm");

const config = JSON.parse(process.argv[1]);
const messages = JSON.parse(fs.readFileSync(config.messagesPath, "utf8"));
const scriptPaths = config.jsPaths || [config.jsPath];

function makeClassList(el) {
  const set = new Set();
  return {
    add: (...cs) => cs.forEach(c => c && set.add(c)),
    remove: (...cs) => cs.forEach(c => set.delete(c)),
    contains: c => set.has(c),
    toggle: (c, force) => {
      if (force === undefined) {
        if (set.has(c)) { set.delete(c); return false; }
        set.add(c); return true;
      }
      if (force) set.add(c); else set.delete(c);
      return !!force;
    },
  };
}

let activeElement = null;
const byId = new Map();
const docListeners = new Map();
const winListeners = new Map();

function matchSimple(node, sel) {
  sel = sel.trim();
  if (!sel) return false;
  if (sel === "[href]") return node.hasAttribute("href");
  if (sel === "[tabindex]:not([tabindex='-1'])") {
    return node.hasAttribute("tabindex") && node.getAttribute("tabindex") !== "-1";
  }
  const notDisabled = sel.endsWith(":not(:disabled)");
  if (notDisabled) {
    if (node.disabled) return false;
    sel = sel.slice(0, -":not(:disabled)".length);
  }
  return node.tagName.toLowerCase() === sel.toLowerCase();
}

const hiddenIds = new Set(config.hiddenIds || []);
function makeEl(tag, id) {
  const attrs = new Map();
  const listeners = new Map();
  const children = [];
  const el = {
    tagName: String(tag || "div").toUpperCase(),
    id: id || "",
    hidden: hiddenIds.has(id),
    disabled: false,
    value: "",
    type: "",
    offsetWidth: 180,
    offsetHeight: 120,
    isConnected: true,
    dataset: {},
    style: { setProperty() {}, removeProperty() {} },
    children,
    childNodes: children,
    get lastChild() { return children[children.length - 1] || null; },
    parentNode: null,
    classList: null,
    get textContent() { return this._text || ""; },
    set textContent(v) { this._text = String(v == null ? "" : v); if (this._text === "") children.length = 0; },
    set className(v) { this._className = String(v || ""); },
    get className() { return this._className || ""; },
    setAttribute(k, v) { attrs.set(k, String(v)); if (k === "id") { this.id = String(v); byId.set(this.id, this); } },
    getAttribute(k) { return attrs.has(k) ? attrs.get(k) : null; },
    hasAttribute(k) { return attrs.has(k); },
    removeAttribute(k) { attrs.delete(k); },
    append(...nodes) { for (const n of nodes) { if (n && typeof n === "object") { n.parentNode = el; children.push(n); } } },
    appendChild(n) { el.append(n); return n; },
    replaceChildren(...nodes) { children.length = 0; el.append(...nodes); },
    remove() { el.isConnected = false; },
    contains(target) {
      if (target === el) return true;
      return children.some(c => c && typeof c.contains === "function" && c.contains(target));
    },
    focus() { activeElement = el; },
    blur() { if (activeElement === el) activeElement = null; },
    getBoundingClientRect() { return { left: 10, right: 90, top: 20, bottom: 48, width: 80, height: 28 }; },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    dispatchEvent(ev) {
      ev.target = ev.target || el;
      for (const fn of listeners.get(ev.type) || []) fn(ev);
    },
    querySelectorAll(selector) {
      const parts = selector.split(",").map(s => s.trim());
      const out = [];
      const walk = node => {
        for (const c of node.children) {
          if (parts.some(p => matchSimple(c, p))) out.push(c);
          walk(c);
        }
      };
      walk(el);
      return out;
    },
    querySelector(selector) { return el.querySelectorAll(selector)[0] || null; },
    closest() { return null; },
    scrollIntoView() {},
    setSelectionRange() {},
    click() { if (typeof el.onclick === "function") el.onclick({ stopPropagation() {}, preventDefault() {}, target: el }); },
  };
  el.classList = makeClassList(el);
  if (id) byId.set(id, el);
  return el;
}

const body = makeEl("body", "__body");
activeElement = body;

const document = {
  body,
  hidden: false,
  get activeElement() { return activeElement; },
  documentElement: makeEl("html", "__html"),
  getElementById(id) {
    if (!byId.has(id)) {
      const el = makeEl("div", id);
      body.append(el);
    }
    return byId.get(id);
  },
  createElement(tag) { return makeEl(tag, ""); },
  createElementNS(_ns, tag) { return makeEl(tag, ""); },
  querySelectorAll() { return []; },
  querySelector() { return null; },
  addEventListener(type, fn) {
    if (!docListeners.has(type)) docListeners.set(type, []);
    docListeners.get(type).push(fn);
  },
  dispatchEvent(ev) {
    ev.target = ev.target || activeElement || body;
    for (const fn of docListeners.get(ev.type) || []) fn(ev);
  },
};

const memStore = () => {
  const m = new Map();
  return {
    getItem: k => m.has(k) ? m.get(k) : null,
    setItem: (k, v) => m.set(k, String(v)),
    removeItem: k => m.delete(k),
  };
};

let confirmCalls = 0;
const sandbox = {
  console,
  document,
  innerWidth: 1280,
  innerHeight: 800,
  devicePixelRatio: 1,
  location: { hash: "", pathname: "/", search: "", reload() {} },
  history: { replaceState() {} },
  sessionStorage: memStore(),
  localStorage: memStore(),
  performance: { now: () => 0 },
  setTimeout: () => 0,
  clearTimeout: () => {},
  requestAnimationFrame: fn => fn(),
  getComputedStyle: () => ({ getPropertyValue: () => "" }),
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  Notification: { permission: "denied" },
  confirm: () => { confirmCalls += 1; return false; },
  alert: () => {},
  fetch: async (url) => {
    const payload = url.startsWith("/api/sessions") || url.startsWith("/api/events") ? []
      : url.startsWith("/api/provider-setup") ? { language: "en", ready: [], local: [], paid: [], clients: [], detected: [], missing: [], allow_commercial: false }
      : url.startsWith("/api/settings") ? { orquestacion: { cadena: [], ejecutores: [] }, permisos: { modo: "preguntar" } }
      : { seq: 0, providers: [], tasks: [], attempts: [], quotas: [], accounts: [], projects: ["general"] };
    return { ok: true, status: 200, json: async () => payload, text: async () => "" };
  },
  addEventListener(type, fn) {
    if (!winListeners.has(type)) winListeners.set(type, []);
    winListeners.get(type).push(fn);
  },
  dispatchWindowEvent(ev) {
    for (const fn of winListeners.get(ev.type) || []) fn(ev);
  },
  URL,
  URLSearchParams,
  Blob: class Blob { constructor(parts, opts) { this.parts = parts; this.type = (opts && opts.type) || ""; } },
  Option: class Option { constructor(text, value) { this.text = text; this.value = value; this.tagName = "OPTION"; } },
  AbortController: class AbortController { constructor() { this.signal = {}; } abort() {} },
  encodeURIComponent,
  decodeURIComponent,
  Math, Date, JSON, Set, Map, Array, Object, String, Number, Boolean, RegExp, Error, Promise,
  synodiaLocale: {
    language: "en",
    messages,
    text: (key, values = {}) => (messages[key] ?? key).replace(/\{([a-z_]+)\}/g, (m, name) => Object.hasOwn(values, name) ? String(values[name]) : m),
  },
};
sandbox.window = sandbox;
sandbox.globalThis = sandbox;
sandbox.self = sandbox;
sandbox.__getConfirmCalls = () => confirmCalls;

vm.createContext(sandbox);
for (const p of scriptPaths) {
  vm.runInContext(fs.readFileSync(p, "utf8"), sandbox, { filename: p });
}
vm.runInContext(config.probe, sandbox, { filename: "probe.js" });
"""


def node_available() -> bool:
    return shutil.which("node") is not None


def run_ui_v2_probe(probe_js: str) -> dict:
    """Load real Planetarium UI scripts in Node with a minimal DOM stub and return JSON output from probe_js."""
    from synodia import ui
    cfg = json.dumps({
        "jsPaths": [str(p) for p in ui.V2_SCRIPTS],
        "messagesPath": str(ROOT / "synodia" / "messages_en.json"),
        "hiddenIds": _hidden_ids(),
        "probe": probe_js,
    })
    proc = subprocess.run(
        ["node", "-e", _DOM_BOOTSTRAP, cfg],
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=20,
        cwd=ROOT,
    )
    if proc.returncode != 0:
        raise AssertionError(f"Node UI probe failed (rc={proc.returncode}):\n{proc.stderr}\n{proc.stdout}")
    return json.loads(proc.stdout.strip().splitlines()[-1])
