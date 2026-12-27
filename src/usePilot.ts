import { defineStore } from "pinia";
import { ref, computed, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
export const bands = [1, 3, 7, 8, 28],
  all = "7FFFFFFFFFFFFFFF";
export const metrics = ["rsrp", "rsrq", "sinr", "rssi"];
export type Sample = {
  time: number;
  network: string;
  band: string;
  cell_id: string;
  pci: string;
  dlbandwidth: string;
  mcs: string;
  [key: string]: any;
};
export type Mode = {
  NetworkMode: string;
  NetworkBand: string;
  LTEBand: string;
};
type Progress = {
  band: number;
  phase: string;
  sample?: Sample;
  error?: string;
};
const call = <T = void>(op: string, data: unknown = null) =>
  invoke<T>("request", { op, data });
export function hex(ids: number[]) {
  return ids
    .reduce((a, b) => a | (1n << BigInt(b - 1)), 0n)
    .toString(16)
    .toUpperCase();
}
export function label(m?: string) {
  if (!m) return "—";
  if (m === all) return "全部 LTE";
  const ids = bands.filter((b) => BigInt("0x" + m) & (1n << BigInt(b - 1)));
  return hex(ids) === m.replace(/^0+/, "").toUpperCase()
    ? ids.map((i) => "B" + i).join(" + ")
    : "0x" + m;
}
export const usePilot = defineStore("pilot", () => {
  const prefs = ref({
    addr: "http://192.168.7.1",
    user: "admin",
    interval: 3,
    wait: 18,
    favorites: [] as string[],
    ...JSON.parse(localStorage.getItem("prefs") || "{}"),
  }) as import("vue").Ref<{
    addr: string;
    user: string;
    interval: number;
    wait: number;
    favorites: string[];
  }>;
  watch(prefs, (v) => localStorage.setItem("prefs", JSON.stringify(v)), {
    deep: true,
  });
  const logged = ref(false),
    busy = ref(false),
    scanning = ref(false),
    pending = ref<Mode>(),
    mode = ref<Mode>(),
    error = ref(""),
    status = ref("尚未連線"),
    paused = ref(false),
    draft = ref("45"),
    rows = ref<Record<number, Progress>>({}),
    progress = ref("尚未掃描"),
    samples = ref<Sample[]>([]),
    latest = ref<Sample>(),
    stale = ref(false);
  const presets = computed(() => [
    ...new Set([
      "44",
      "8000040",
      "8000004",
      "45",
      "8000044",
      ...prefs.value.favorites,
    ]),
  ]);
  const locked = computed(() => !logged.value || busy.value || !!pending.value);
  let timer = 0,
    reading = false,
    failures = 0,
    epoch = 0,
    cancelled = false,
    failed = false;
  const events = listen<Progress>("progress", ({ payload: v }) => {
    if (v.phase === "restore") {
      progress.value = "正在還原並回讀設定…";
      return;
    }
    if (v.error && !cancelled) failed = true;
    rows.value[v.band] = v;
    if (v.sample) latest.value = v.sample;
    progress.value =
      "掃描 B" + v.band + "　" + (bands.indexOf(v.band) + 1) + " / 5";
  }).then(
    () => true,
    () => false,
  );
  async function refresh(manual = false) {
    if (reading || !logged.value || busy.value || (!manual && paused.value))
      return;
    clearTimeout(timer);
    reading = true;
    const id = epoch;
    try {
      const s = await call<Sample>("sample");
      if (id !== epoch) return;
      latest.value = s;
      samples.value = [...samples.value.slice(-359), s];
      failures = 0;
      stale.value = false;
      status.value = "更新於 " + new Date(s.time).toLocaleTimeString();
      if (manual) mode.value = await call<Mode>("mode");
    } catch (e) {
      if (id !== epoch) return;
      stale.value = true;
      failures++;
      status.value = String(e);
      if (/10800|10801|100003|12500/.test(String(e)) || failures >= 5) {
        paused.value = true;
        error.value = "監控已暫停，請檢查連線或重新登入。" + e;
      } else status.value += " · 等待重連";
    } finally {
      reading = false;
      schedule();
    }
  }
  function schedule() {
    clearTimeout(timer);
    if (logged.value && !paused.value && !busy.value)
      timer = window.setTimeout(
        () => refresh(),
        Math.max(
          1,
          Math.min(60, Number(prefs.value.interval) || 3),
          failures ? Math.min(30, 2 ** failures) : 0,
        ) * 1000,
      );
  }
  watch(paused, schedule);
  async function login(password: string) {
    if (busy.value) return;
    busy.value = true;
    error.value = "";
    epoch++;
    try {
      const { addr, user } = prefs.value;
      const info = await call<{ mode: Mode; pending: Mode }>("login", {
        addr,
        user,
        password,
      });
      mode.value = info.mode;
      pending.value = info.pending;
      logged.value = true;
      paused.value = false;
      failures = 0;
      draft.value = label(info.mode.LTEBand).startsWith("0x")
        ? "0"
        : info.mode.LTEBand;
      samples.value = (await call<Sample[]>("history")).slice(-360);
    } catch (e) {
      error.value = String(e);
    } finally {
      busy.value = false;
      await refresh(true);
    }
  }
  async function logout() {
    busy.value = true;
    epoch++;
    clearTimeout(timer);
    try {
      await call("logout");
      logged.value = false;
      latest.value = mode.value = pending.value = undefined;
      samples.value = [];
      rows.value = {};
      progress.value = "尚未掃描";
      status.value = "尚未連線";
      error.value = "";
    } catch (e) {
      error.value = String(e);
    } finally {
      busy.value = false;
    }
  }
  async function change(op: "set" | "scan" | "recover") {
    if (busy.value || !logged.value) return;
    busy.value = true;
    epoch++;
    clearTimeout(timer);
    error.value = "";
    if (op === "scan") {
      scanning.value = true;
      rows.value = {};
      failed = cancelled = false;
      progress.value = "讀取原設定…";
    }
    try {
      if (op === "scan" && !(await events)) throw Error("無法接收掃描事件");
      mode.value = await call<Mode>(
        op,
        op === "scan" ? Number(prefs.value.wait) || 18 : draft.value,
      );
      pending.value = undefined;
      if (op !== "set")
        progress.value =
          (failed
            ? "掃描失敗"
            : cancelled
              ? "已取消"
              : op === "scan"
                ? "掃描完成"
                : "復原完成") +
          " · 已還原 " +
          label(mode.value.LTEBand);
    } catch (e) {
      error.value = String(e);
      if (op === "scan") progress.value = "掃描中止 · 請檢查設定";
      try {
        pending.value = await call<Mode>("pending");
      } catch {
        error.value += " · 請重連確認";
      }
    } finally {
      scanning.value = false;
      busy.value = false;
      await refresh(true);
    }
  }
  async function cancel() {
    cancelled = true;
    progress.value = "取消中…";
    try {
      await call("cancel");
    } catch (e) {
      error.value = String(e);
    }
  }
  function toggle(b: number) {
    let n = draft.value === all ? 0n : BigInt("0x" + draft.value);
    draft.value = (n ^ (1n << BigInt(b - 1))).toString(16).toUpperCase();
  }
  function favorite() {
    const p = prefs.value,
      k = draft.value;
    p.favorites = p.favorites.includes(k)
      ? p.favorites.filter((m) => m !== k)
      : [...p.favorites, k];
  }
  async function save(scan: boolean) {
    try {
      const list = scan
        ? Object.values(rows.value).map((v) => ({
            requested: v.band,
            result: v.error || v.phase,
            ...v.sample,
          }))
        : await call<Sample[]>("history");
      if (!list.length) throw Error("尚無紀錄");
      const keys = [
        ...(scan ? ["requested", "result"] : []),
        "time",
        "band",
        "network",
        "cell_id",
        "pci",
        ...metrics,
        "dlbandwidth",
        "mcs",
      ];
      const quote = (v: unknown) => {
        let s = String(v ?? "");
        if (/^\s*[=+@-]/.test(s) && !/^[-+]?[0-9.]+(dBm|dB)?$/.test(s))
          s = "'" + s;
        return '"' + s.replaceAll('"', '""') + '"';
      };
      const csv = [
        keys.join(","),
        ...list.map((row) =>
          keys
            .map((k) =>
              quote(
                k === "time" && row.time
                  ? new Date(row.time).toISOString()
                  : (row as any)[k],
              ),
            )
            .join(","),
        ),
      ].join("\r\n");
      await call("export", csv);
    } catch (e) {
      error.value = String(e);
    }
  }
  return {
    prefs,
    logged,
    paused,
    busy,
    scanning,
    pending,
    mode,
    status,
    error,
    stale,
    latest,
    samples,
    rows,
    progress,
    draft,
    presets,
    locked,
    login,
    logout,
    refresh,
    toggle,
    favorite,
    change,
    cancel,
    save,
  };
});
