import init, { Kiln } from "./pkg/kiln_wasm.js";

const $ = (id) => document.getElementById(id);
const asset = (p) => new URL(p, import.meta.url);
const src = $("src"), gutter = $("gutter"), tile = $("tile"), verdict = $("verdict"), counts = $("counts");
const issuesEl = $("issues"), output = $("output"), exampleSel = $("example"), profileSel = $("profile");
let kiln = null;
let mode = "validate";
let timer = null;
let lastIssues = [];

function setTile(state, title, sub) {
  tile.dataset.state = state;
  verdict.textContent = title;
  counts.textContent = sub;
}

function renderGutter(issues = lastIssues) {
  const n = src.value.split("\n").length;
  const hits = new Map();
  for (const i of issues) {
    if (!i.line) continue;
    const prev = hits.get(i.line);
    const sev = i.severity === "fatal" ? "error" : i.severity;
    if (prev !== "error") hits.set(i.line, sev === "error" ? "error" : prev || sev);
  }
  let html = "";
  for (let l = 1; l <= n; l++) {
    const h = hits.get(l);
    html += h === "error" || h === "warning" ? `<span class="hit-${h}">${l}</span>\n` : `${l}\n`;
  }
  gutter.innerHTML = html;
  gutter.scrollTop = src.scrollTop;
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function goToLine(line) {
  const lines = src.value.split("\n");
  let pos = 0;
  for (let i = 0; i < line - 1 && i < lines.length; i++) pos += lines[i].length + 1;
  src.focus();
  src.setSelectionRange(pos, pos + (lines[line - 1] || "").length);
  src.scrollTop = Math.max(0, (line - 6) * 20);
}

function validate() {
  if (!kiln) return;
  const text = src.value.trim();
  output.hidden = true;
  issuesEl.hidden = false;
  if (!text) {
    lastIssues = [];
    renderGutter();
    issuesEl.innerHTML = "";
    setTile("idle", "Paste a resource", "JSON or XML, any FHIR R4 resource type");
    return;
  }
  const profiles = profileSel.value ? [profileSel.value] : [];
  const r = JSON.parse(kiln.validate(text, JSON.stringify(profiles)));
  lastIssues = r.issues;
  const e = r.issues.filter((i) => i.severity === "error" || i.severity === "fatal").length;
  const w = r.issues.filter((i) => i.severity === "warning").length;
  const inf = r.issues.length - e - w;
  const ms = Number(r.ms) < 1 ? "under 1 ms" : `${Math.round(Number(r.ms))} ms`;
  const extra = [w ? plural(w, "warning") : "", inf ? `${inf} information` : ""].filter(Boolean).join(" and ");
  if (e) setTile("invalid", `Not valid: ${plural(e, "error")}`, `${extra ? `Also ${extra}. ` : ""}Checked in ${ms}.`);
  else if (w) setTile("warn", "Valid, with warnings", `${plural(w, "warning")} and ${inf} information. Checked in ${ms}.`);
  else setTile("valid", "Valid", `No errors or warnings. Checked in ${ms}.`);
  issuesEl.innerHTML = "";
  for (const i of r.issues) {
    const li = document.createElement("li");
    li.className = "issue";
    li.dataset.sev = i.severity;
    li.tabIndex = 0;
    const sev = i.severity === "information" ? "Info" : i.severity[0].toUpperCase() + i.severity.slice(1);
    li.innerHTML = `<span class="sev"></span><span class="where"></span><span class="line"></span><span class="msg"></span>`;
    li.querySelector(".sev").textContent = sev;
    li.querySelector(".where").textContent = i.path || "(document)";
    li.querySelector(".line").textContent = i.line ? `line ${Number(i.line)}` : "";
    li.querySelector(".msg").textContent = i.message;
    const line = Number(i.line);
    if (line) {
      li.addEventListener("click", () => goToLine(line));
      li.addEventListener("keydown", (ev) => { if (ev.key === "Enter") goToLine(line); });
    }
    issuesEl.appendChild(li);
  }
  renderGutter();
}

function runFhirpath() {
  const expr = $("fp-expr").value;
  const r = JSON.parse(kiln.fhirpath(expr, src.value));
  issuesEl.hidden = true;
  output.hidden = false;
  lastIssues = [];
  renderGutter();
  if (r.error) {
    setTile("invalid", "Expression failed", r.error);
    output.textContent = "";
    return;
  }
  setTile("valid", plural(r.result.length, "result"), "Evaluated against the resource in the editor");
  output.textContent = r.result.map((x) => (typeof x.value === "string" ? `${x.value}    ${x.type}` : `${JSON.stringify(x.value, null, 2)}    ${x.type}`)).join("\n") || "(empty collection)";
}

function runConvert() {
  const text = src.value.trim();
  const to = text.startsWith("<") ? "json" : "xml";
  issuesEl.hidden = true;
  output.hidden = false;
  lastIssues = [];
  renderGutter();
  const out = kiln.convert(text, to);
  output.textContent = out;
  if (out.startsWith("Cannot convert")) setTile("invalid", "Can't convert this", out.replace("Cannot convert: ", ""));
  else setTile("valid", `Converted to ${to.toUpperCase()}`, "Same content, the other format");
}

function run() {
  if (!kiln) return;
  try {
    if (mode === "validate") validate();
    else if (mode === "fhirpath") runFhirpath();
    else runConvert();
  } catch (err) {
    setTile("invalid", "Something went wrong", String(err));
  }
}

function schedule() {
  clearTimeout(timer);
  timer = setTimeout(run, 220);
}

async function loadExample(name) {
  if (!name) return;
  const r = await fetch(asset(`examples/${name}`));
  src.value = await r.text();
  if (mode === "fhirpath") {
    const first = src.value.match(/"resourceType"\s*:\s*"(\w+)"|<(\w+) xmlns/);
    const rt = first ? first[1] || first[2] : "Resource";
    $("fp-expr").value = rt === "Patient" ? "Patient.name.where(use = 'official').given.first()" : `${rt}.descendants().count()`;
  }
  renderGutter([]);
  run();
}

function refreshProfiles() {
  const current = profileSel.value;
  const list = JSON.parse(kiln.profiles()).sort();
  profileSel.innerHTML = `<option value="">Base specification only</option>` + list.map((u) => `<option></option>`).join("");
  list.forEach((u, i) => { profileSel.options[i + 1].value = u; profileSel.options[i + 1].textContent = u.replace(/^https?:\/\//, ""); });
  profileSel.value = list.includes(current) ? current : "";
}

async function boot() {
  await init();
  kiln = new Kiln();
  const [core, tx] = await Promise.all([fetch(asset("data/r4-core.tgz")), fetch(asset("data/r4-terminology.tgz"))]);
  kiln.loadPackage(new Uint8Array(await core.arrayBuffer()));
  kiln.loadPackage(new Uint8Array(await tx.arrayBuffer()));
  refreshProfiles();
  await loadExample(exampleSel.value);
}

src.addEventListener("input", () => { exampleSel.value = ""; renderGutter(); schedule(); });
src.addEventListener("scroll", () => { gutter.scrollTop = src.scrollTop; });
src.addEventListener("keydown", (e) => {
  if (e.key === "Tab" && !e.shiftKey) {
    e.preventDefault();
    const s = src.selectionStart;
    src.setRangeText("  ", s, src.selectionEnd, "end");
    schedule();
  }
});
exampleSel.addEventListener("change", () => loadExample(exampleSel.value));
profileSel.addEventListener("change", run);
$("fp-expr").addEventListener("input", schedule);
$("defs").addEventListener("change", async (e) => {
  let loaded = 0;
  for (const f of e.target.files) {
    try {
      if (f.name.endsWith(".tgz")) kiln.loadPackage(new Uint8Array(await f.arrayBuffer()));
      else kiln.addResource(await f.text(), f.name);
      loaded++;
    } catch (err) {
      setTile("invalid", `Couldn't load ${f.name}`, String(err));
      return;
    }
  }
  refreshProfiles();
  counts.textContent = `Loaded ${plural(loaded, "file")}`;
  run();
});
document.querySelectorAll(".modes button").forEach((b) =>
  b.addEventListener("click", () => {
    mode = b.dataset.mode;
    document.querySelectorAll(".modes button").forEach((x) => x.setAttribute("aria-selected", String(x === b)));
    $("fp-row").hidden = mode !== "fhirpath";
    $("profile-field").hidden = mode !== "validate";
    if (mode === "fhirpath" && src.value.trim() === "") loadExample("patient-valid.json");
    run();
  })
);

document.querySelectorAll(".cheats tbody tr").forEach((tr) => {
  const expr = tr.querySelector("code")?.textContent;
  if (!expr) return;
  tr.tabIndex = 0;
  const use = async () => {
    const want = expr.startsWith("Bundle") ? "bundle-document.json" : expr.startsWith("Observation") ? "observation-broken.json" : "patient-valid.json";
    if (exampleSel.value !== want) { exampleSel.value = want; await loadExample(want); }
    $("fp-expr").value = expr;
    run();
    $("fp-expr").scrollIntoView({ behavior: "smooth", block: "center" });
  };
  tr.addEventListener("click", use);
  tr.addEventListener("keydown", (e) => { if (e.key === "Enter") use(); });
});
const startMode = document.body.dataset.mode;
if (startMode && startMode !== "validate") document.querySelector(`.modes button[data-mode="${startMode}"]`)?.click();
renderGutter([]);
boot().catch((err) => setTile("invalid", "Kiln could not start", String(err)));
