// The panel. Lys opens it with a ticket after the `#`, which is changed for a pass that lasts until the tab closes.
const $ = id => document.getElementById(id);
const make = (tag, o = {}, ...inside) => {
  const e = Object.assign(document.createElement(tag), o);
  e.append(...inside.filter(x => x != null));
  return e;
};
const draw = (tag, o = {}) => {
  const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(o)) k === "text" ? (e.textContent = v) : e.setAttribute(k, v);
  return e;
};
const number = new Intl.NumberFormat("fr");
const percent = new Intl.NumberFormat("fr", { style: "percent" });
const longDate = new Intl.DateTimeFormat("fr", { dateStyle: "long", timeZone: "UTC" });
const shortDate = new Intl.DateTimeFormat("fr", { day: "numeric", month: "short", timeZone: "UTC" });
const count = (n, one, many = one + "s") => `${number.format(n)} ${n < 2 ? one : many}`;
function size(bytes) {
  const units = ["octet", "kilobyte", "megabyte", "gigabyte"];
  let i = 0;
  while (bytes >= 1024 && i < 3) (bytes /= 1024), i++;
  return i ? new Intl.NumberFormat("fr", { style: "unit", unit: units[i], maximumFractionDigits: 1 }).format(bytes) : count(bytes, "octet");
}

function close(title, text) {
  sessionStorage.removeItem("pass");
  if (title) [$("why").textContent, $("how").textContent] = [title, text];
  [$("app").hidden, $("closed").hidden] = [true, false];
}
async function ask(path, o = {}) {
  const r = await fetch(path, o);
  if (!r.ok) throw r.status;
  return r.json();
}

const tile = (name, value, detail) => make("div", { className: "card" }, make("small", { textContent: name }), make("b", { textContent: value }), detail && make("small", { textContent: detail }));

/* The computers of each day */
let numbers = null;
let period = 30;
function showChart() {
  const days = numbers.days.slice(-period);
  for (const b of document.querySelectorAll("[data-days]")) b.setAttribute("aria-pressed", String(+b.dataset.days === period));
  if (!numbers.days.some(d => d.computers)) {
    $("chart").replaceChildren(make("div", { className: "none" }, make("h3", { textContent: "Personne pour l'instant" }),
      make("p", { textContent: "La courbe commence avec la première personne qui accepte d'être comptée dans Lys." })));
    return;
  }
  const plot = make("div", { className: "plot", tabIndex: 0, role: "img", ariaLabel: `Ordinateurs par jour, ${period} derniers jours. Les flèches lisent chaque jour.` });
  const tip = make("div", { className: "tip", hidden: true });
  const table = make("table", {}, make("thead", {}, make("tr", {}, ...["Jour", "Ordinateurs", "Nouveaux"].map(x => make("th", { textContent: x, scope: "col" })))),
    make("tbody", {}, ...days.toReversed().map(d => make("tr", {}, make("td", { textContent: longDate.format(new Date(d.day)) }), make("td", { textContent: number.format(d.computers) }), make("td", { textContent: number.format(d.new) })))));
  $("chart").replaceChildren(plot, make("details", {}, make("summary", { textContent: "Voir les chiffres" }), make("div", { className: "scroll" }, table)));

  const [w, h] = [plot.clientWidth, plot.clientHeight];
  const top = Math.max(...days.map(d => d.computers), 1);
  // Round steps, and never half a computer.
  const step = [1, 2, 5].flatMap(n => [n, n * 10, n * 100, n * 1e3, n * 1e4, n * 1e5]).sort((a, b) => a - b).find(s => top / s <= 4);
  const max = Math.ceil(top / step) * step;
  const left = 8 + number.format(max).length * 8;
  const x = i => left + (i * (w - left - 8)) / (days.length - 1);
  const y = v => 8 + (h - 36) * (1 - v / max);
  const svg = draw("svg", { "aria-hidden": "true" });
  for (let v = 0; v <= max; v += step) {
    svg.append(draw("line", { class: "grid", x1: left, x2: w, y1: y(v), y2: y(v) }), draw("text", { x: left - 8, y: y(v) + 4, "text-anchor": "end", text: number.format(v) }));
  }
  const labels = Math.max(2, Math.min(6, Math.floor(w / 110)));
  for (let k = 0; k < labels; k++) {
    const i = Math.round((k * (days.length - 1)) / (labels - 1));
    svg.append(draw("text", { x: x(i), y: h - 4, "text-anchor": k ? (k === labels - 1 ? "end" : "middle") : "start", text: shortDate.format(new Date(days[i].day)) }));
  }
  const line = days.map((d, i) => `${x(i).toFixed(1)},${y(d.computers).toFixed(1)}`).join("L");
  const cross = draw("line", { class: "cross", y1: 8, y2: y(0), visibility: "hidden" });
  const dot = draw("circle", { class: "dot", r: 5, visibility: "hidden" });
  svg.append(draw("path", { class: "area", d: `M${x(0)},${y(0)}L${line}L${x(days.length - 1)},${y(0)}Z` }), draw("path", { class: "curve", d: "M" + line }), cross, dot);
  plot.append(svg, tip);

  let at = -1;
  const show = i => {
    at = i;
    for (const e of [cross, dot]) e.setAttribute("visibility", i < 0 ? "hidden" : "visible");
    tip.hidden = i < 0;
    if (i < 0) return;
    const d = days[i];
    cross.setAttribute("x1", x(i)), cross.setAttribute("x2", x(i));
    dot.setAttribute("cx", x(i)), dot.setAttribute("cy", y(d.computers));
    tip.replaceChildren(make("b", { textContent: count(d.computers, "ordinateur") }), make("small", { textContent: longDate.format(new Date(d.day)) }),
      d.new ? make("small", { textContent: `dont ${count(d.new, "nouveau", "nouveaux")}` }) : null);
    tip.style.left = Math.min(Math.max(x(i) - tip.offsetWidth / 2, 0), w - tip.offsetWidth) + "px";
    tip.style.top = (y(d.computers) > tip.offsetHeight + 16 ? y(d.computers) - tip.offsetHeight - 12 : y(d.computers) + 12) + "px";
  };
  plot.onpointermove = e => show(Math.max(0, Math.min(days.length - 1, Math.round(((e.clientX - plot.getBoundingClientRect().left - left) / (w - left - 8)) * (days.length - 1)))));
  plot.onpointerleave = plot.onblur = () => show(-1);
  plot.onkeydown = e => {
    const to = { ArrowLeft: at < 0 ? days.length - 1 : at - 1, ArrowRight: at + 1, Home: 0, End: days.length - 1 }[e.key];
    if (to == null) return;
    e.preventDefault();
    show(Math.max(0, Math.min(days.length - 1, to)));
  };
}

const languages = new Intl.DisplayNames("fr", { type: "language" });
function showParts() {
  const groups = [["Versions de Lys", "version", v => "Lys " + v], ["Systèmes", "windows", v => v === "linux" ? "Linux" : "Windows " + v], ["Langues", "language", v => languages.of(v).replace(/^./, c => c.toUpperCase())]];
  $("parts").replaceChildren(...groups.map(([title, kind, name]) => {
    const all = numbers.parts.filter(p => p.kind === kind);
    const total = all.reduce((n, p) => n + p.total, 0);
    // Small ones are one line, so that the list stays short.
    const lines = all.length > 6 ? [...all.slice(0, 5), { value: null, total: all.slice(5).reduce((n, p) => n + p.total, 0) }] : all;
    return make("div", { className: "card" }, make("div", {}, make("h3", { textContent: title }), make("small", { textContent: "Sur les 7 derniers jours" })),
      ...lines.map(p => {
        const bar = make("i");
        bar.style.width = (100 * p.total) / total + "%";
        return make("div", { className: "part" }, make("span", { textContent: p.value === null ? "Autres" : name(p.value) }), make("span", { textContent: percent.format(p.total / total) }), make("div", { className: "bar" }, bar));
      }), lines.length ? null : make("small", { textContent: "Rien à montrer pour l'instant" }));
  }));
}

/* Downloads, which GitHub counts */
const DAY = 864e5;
async function readReleases() {
  const all = await ask("https://api.github.com/repos/Lys-Browser/lys/releases?per_page=100");
  let end = Date.now();
  return all.filter(r => !r.draft).sort((a, b) => b.published_at.localeCompare(a.published_at)).map(r => {
    const of = name => r.assets.find(a => a.name === name)?.download_count ?? 0;
    const from = Date.parse(r.published_at);
    const days = (end - from) / DAY;
    end = from;
    return { name: r.tag_name.replace(/^v/, ""), from, days, setup: of("Lys-setup.exe"), alone: of("Lys.exe"), checks: of("update.json") };
  });
}
function showReleases(releases) {
  if (!releases) return $("releases").replaceChildren(make("p", { textContent: "GitHub ne répond pas. Réessaie dans quelques minutes." }));
  const cells = (tag, v) => make("tr", {}, ...v.map(x => make(tag, tag === "th" ? { scope: "col", textContent: x } : { textContent: x })));
  $("releases").replaceChildren(make("table", {},
    make("thead", {}, cells("th", ["Version", "Publiée le", "Installateur", "Sans installation", "Vérifications de mise à jour"])),
    make("tbody", {}, ...releases.map(r => cells("td", [r.name, longDate.format(r.from), number.format(r.setup), number.format(r.alone), number.format(r.checks)])))));
}

function showAll(releases) {
  const t = numbers.totals;
  // Each installed copy asks for the last version once a day, so a whole day of requests is about one per computer.
  const last = releases?.find(r => r.days >= 1) ?? releases?.[0];
  $("usage-tiles").replaceChildren(
    tile("Actifs par jour, estimation", last ? "≈ " + number.format(Math.round(last.checks / Math.max(1, last.days))) : "–", last ? `D'après les mises à jour, avec la ${last.name}` : "GitHub ne répond pas"),
    tile("Comptés aujourd'hui", number.format(t.counted_day), "Ont accepté d'être comptés"),
    tile("Cette semaine", number.format(t.counted_week), "Depuis lundi"),
    tile("Ce mois-ci", number.format(t.counted_month), `${number.format(t.counted)} depuis le début`));
  $("account-tiles").replaceChildren(
    tile("Comptes", number.format(t.accounts), `${number.format(t.accounts_week)} de plus en 7 jours`),
    tile("Ordinateurs connectés", number.format(t.devices), `${count(t.devices_day, "actif")} en 24 heures, ${number.format(t.devices_week)} en 7 jours`),
    tile("Liens partagés", number.format(t.shares), "Qui marchent encore"));
  $("server-tiles").replaceChildren(
    tile("État", "En marche", "Le serveur et sa base répondent"),
    tile("Données des comptes", size(t.bytes), "Chiffrées, illisibles d'ici"),
    tile("Base de données", size(t.database), "Taille totale sur le disque"));
  showReleases(releases);
  showParts();
  showChart();
  $("time").textContent = "À jour à " + new Date().toLocaleTimeString("fr", { hour: "2-digit", minute: "2-digit" });
}

async function load() {
  $("again").disabled = true;
  try {
    const [n, releases] = await Promise.all([ask("/v1/admin/numbers", { headers: { authorization: "Bearer " + sessionStorage.getItem("pass") } }), readReleases().catch(() => null)]);
    numbers = n;
    [$("app").hidden, $("closed").hidden] = [false, true];
    showAll(releases);
  } catch (e) {
    if (e === 401 || e === 404) close();
    else if (numbers) $("time").textContent = "Le serveur ne répond pas";
    else close("Le serveur ne répond pas", "Réessaie dans quelques minutes.");
  }
  $("again").disabled = false;
}
async function start() {
  const key = location.hash.slice(1);
  if (key.length > 40) {
    history.replaceState(null, "", location.pathname);
    try {
      const pass = await ask("/v1/admin/pass", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ key }) });
      sessionStorage.setItem("pass", pass.key);
    } catch {}
  }
  sessionStorage.getItem("pass") ? load() : close();
}

$("again").onclick = load;
for (const b of document.querySelectorAll("[data-days]")) b.onclick = () => ((period = +b.dataset.days), showChart());
let width = 0;
addEventListener("resize", () => {
  if (numbers && innerWidth !== width) (width = innerWidth), showChart();
});
const links = [...document.querySelectorAll("nav a")];
const seen = new IntersectionObserver(v => {
  for (const x of v) if (x.isIntersecting) for (const a of links) a.hash === "#" + x.target.id ? a.setAttribute("aria-current", "true") : a.removeAttribute("aria-current");
}, { rootMargin: "-20% 0px -70% 0px" });
for (const s of document.querySelectorAll("section")) seen.observe(s);
start();
