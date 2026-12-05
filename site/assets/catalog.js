// Door catalog: filter and sort the table on the page.
(() => {
  const table = document.getElementById("catalog");
  if (!table) return;
  const tbody = table.tBodies[0];
  const rows = [...tbody.rows];
  const $ = (id) => document.getElementById(id);
  const q = $("f-q"), plat = $("f-plat"), auto = $("f-auto"), key = $("f-key"), tri = $("f-triage"), count = $("f-count");

  // Filters live in the URL (?q=dragon&plat=linux) so a filtered view can be shared.
  const params = new URLSearchParams(location.search);
  if (params.has("q")) q.value = params.get("q");
  if (params.has("plat")) plat.value = params.get("plat");
  if (params.get("auto") === "1") auto.checked = true;
  if (params.get("key") === "1") key.checked = true;
  if (tri && params.has("triage")) tri.value = params.get("triage");

  function apply() {
    const words = q.value.toLowerCase().split(/\s+/).filter(Boolean);
    let shown = 0;
    for (const r of rows) {
      const d = r.dataset;
      const p = d.plat.split(" ");
      let ok = words.every((w) => d.search.includes(w));
      if (ok && plat.value === "run") ok = d.run === "1";
      else if (ok && plat.value === "other") ok = !p.includes("linux") && !p.includes("dos") && d.plat !== "";
      else if (ok && plat.value === "linux") ok = p.includes("linux") || p.includes("source");
      else if (ok && plat.value) ok = p.includes(plat.value);
      if (ok && auto.checked) ok = d.auto === "1";
      if (ok && key.checked) ok = d.key === "1";
      if (ok && tri && tri.value) ok = d.triage === tri.value;
      r.hidden = !ok;
      shown += ok;
    }
    count.textContent = `${shown} of ${rows.length} doors`;
    const u = new URLSearchParams();
    if (q.value) u.set("q", q.value);
    if (plat.value !== "run") u.set("plat", plat.value);
    if (auto.checked) u.set("auto", "1");
    if (key.checked) u.set("key", "1");
    if (tri && tri.value) u.set("triage", tri.value);
    history.replaceState(null, "", u.toString() ? `?${u}` : location.pathname);
  }

  for (const el of [q, plat, auto, key, tri].filter(Boolean)) {
    el.addEventListener(el === q ? "input" : "change", apply);
  }

  // Sorting: click a header; click again to reverse.
  let sortKey = "title", dir = 1;
  for (const th of table.querySelectorAll("th[data-sort]")) {
    th.tabIndex = 0;
    const go = () => {
      const k = th.dataset.sort;
      dir = k === sortKey ? -dir : 1;
      sortKey = k;
      for (const h of table.querySelectorAll("th[data-sort]")) h.removeAttribute("aria-sort");
      th.setAttribute("aria-sort", dir > 0 ? "ascending" : "descending");
      const val = (r) => (k === "year" ? Number(r.dataset.year) : r.dataset[k]);
      rows.sort((a, b) => (val(a) > val(b) ? dir : val(a) < val(b) ? -dir : 0));
      tbody.append(...rows);
    };
    th.addEventListener("click", go);
    th.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); go(); } });
  }

  // Copy an install command.
  tbody.addEventListener("click", async (e) => {
    const b = e.target.closest("button.copy");
    if (!b) return;
    try {
      await navigator.clipboard.writeText(b.dataset.copy);
      b.classList.add("copied");
      setTimeout(() => b.classList.remove("copied"), 1200);
    } catch {
      window.prompt("Install command:", b.dataset.copy);
    }
  });

  apply();
})();
