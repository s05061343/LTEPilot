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
      if (stale.value) note("已恢復連線");
      latest.value = s;
      samples.value = [...samples.value.slice(-359), s];
      failures = 0;
      stale.value = false;
      status.value = "更新於 " + new Date(s.time).toLocaleTimeString();
      if (manual || !mode.value) mode.value = await call<Mode>("mode");
    } catch (e) {
      if (id !== epoch) return;
      stale.value = true;
      failures++;
      const last = latest.value
        ? " · 最後更新 " + new Date(latest.value.time).toLocaleString()
        : "";
      if (String(e).includes("認證已停止")) {
        paused.value = true;
        status.value = "監控已暫停" + last;
        fail(e);
      } else {
        if (failures === 1) note("連線暫時中斷 · " + e);
        status.value = "自動重連中" + last;
      }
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
  type Info = {
    mode?: Mode;
    pending?: Mode;
    waiting?: boolean;
    warning?: string;
    vaultError?: string;
  };
  const profile = computed(() =>
    JSON.stringify([prefs.value.addr, prefs.value.user]),
  );
  function defaults() {
    return {
      target: "45",
      startup: false,
      monitor: false,
      repair: false,
      seconds: 30,
      notify: true,
    };
  }
  function loadSettings() {
    const key = "device:" + profile.value;
    const stored = JSON.parse(localStorage.getItem(key) || "{}");
    if (stored.remember && !stored.loginV2) {
      // Legacy builds persisted auto=false on session failures. Only repair affected profiles.
      if (
        stored.auto === undefined ||
        /已停止自動登入 · Huawei API 12500[123]/.test(
          localStorage.getItem("journal:" + profile.value) || "",
        )
      )
        stored.auto = true;
      stored.loginV2 = true;
      localStorage.setItem(key, JSON.stringify(stored));
    }
    return {
      remember: false,
      auto: false,
      policy: defaults(),
      loginV2: true,
      ...stored,
    } as {
      remember: boolean;
      auto: boolean;
      policy: ReturnType<typeof defaults>;
    };
  }
  const settings = ref(loadSettings()),
    plan = ref({ ...settings.value.policy }),
    remember = ref(settings.value.remember),
    auto = ref(settings.value.auto),
    waiting = ref(settings.value.auto && settings.value.remember),
    boot = ref(false),
    syncTarget = ref(true),
    guardStatus = ref(""),
    guardPaused = ref(false),
    checked = ref(""),
    notes = ref<string[]>(
      JSON.parse(localStorage.getItem("journal:" + profile.value) || "[]"),
    );
  let retryVault: number | undefined;
  watch(
    remember,
    (enabled) => {
      if (enabled && !settings.value.remember) auto.value = true;
    },
    { flush: "sync" },
  );
  watch(profile, () => {
    settings.value = loadSettings();
    remember.value = settings.value.remember;
    auto.value = settings.value.auto;
    plan.value = { ...settings.value.policy };
    notes.value = JSON.parse(
      localStorage.getItem("journal:" + profile.value) || "[]",
    );
    guardStatus.value = "";
    checked.value = "";
    guardPaused.value = false;
  });
  function persist() {
    localStorage.setItem(
      "device:" + profile.value,
      JSON.stringify(settings.value),
    );
  }
  function note(s: string) {
    notes.value = [
      new Date().toLocaleString() + "　" + s,
      ...notes.value,
    ].slice(0, 100);
    localStorage.setItem(
      "journal:" + profile.value,
      JSON.stringify(notes.value),
    );
  }
  function fail(e: unknown) {
    error.value = String(e);
    note(error.value);
  }
  async function setBoot(enabled?: boolean) {
    try {
      boot.value = await call<boolean>("autostart", enabled ?? null);
    } catch (e) {
      fail("開機啟動設定無法使用 · " + e);
    }
  }
  async function forget() {
    busy.value = true;
    try {
      await call("forget", { addr: prefs.value.addr, user: prefs.value.user });
      settings.value.auto =
        auto.value =
        settings.value.remember =
        remember.value =
          false;
      persist();
      note("已移除儲存的密碼");
    } catch (e) {
      fail(e);
    } finally {
      busy.value = false;
      schedule();
    }
  }
  function setAuto(enabled: boolean) {
    settings.value.auto = auto.value = enabled;
    persist();
  }
  async function savePlan() {
    const next = { ...plan.value };
    if (
      !Number.isInteger(next.seconds) ||
      next.seconds < 10 ||
      next.seconds > 3600
    ) {
      error.value = "間隔需為 10 至 3600 的整數";
      return;
    }
    busy.value = true;
    try {
      await call("policy", next);
      verifying.value = false;
      settings.value.policy = next;
      persist();
      guardPaused.value = false;
      guardStatus.value = next.monitor
        ? "等待檢查"
        : next.startup
          ? "下次登入時套用"
          : "已停用";
      error.value = "";
      note("已儲存守護設定 · " + label(next.target));
    } catch (e) {
      fail(e);
    } finally {
      busy.value = false;
      schedule();
    }
  }
  async function connected(info: Info) {
    waiting.value = false;
    logged.value = true;
    mode.value = info.mode;
    pending.value = info.pending;
    paused.value = false;
    failures = 0;
    stale.value = false;
    guardPaused.value = false;
    guardStatus.value = "";
    checked.value = "";
    draft.value =
      info.mode && !label(info.mode.LTEBand).startsWith("0x")
        ? info.mode.LTEBand
        : settings.value.policy.target;
    note("認證成功");
    if (info.warning) fail(info.warning);
    if (info.vaultError) fail(info.vaultError);
    try {
      samples.value = (await call<Sample[]>("history")).slice(-360);
    } catch (e) {
      fail("已登入，但歷史紀錄載入失敗 · " + e);
    }
  }
  async function login(password: string, saved = false, automatic = false) {
    if (busy.value) return;
    busy.value = true;
    error.value = "";
    epoch++;
    try {
      const { addr, user } = prefs.value;
      const info = await call<Info>("login", {
        addr,
        user,
        password,
        saved,
        auto: automatic,
        remember: remember.value,
        policy: settings.value.policy,
      });
      if (info.waiting) {
        waiting.value = true;
        status.value = "等待路由器上線";
        note("暫時無法連線，將自動重試");
        return;
      }
      if (!saved && remember.value && !info.vaultError) {
        settings.value.remember = true;
        settings.value.auto = auto.value;
        persist();
      }
      if (!saved && !remember.value && settings.value.remember) {
        await forget();
        busy.value = true;
      }
      await connected(info);
    } catch (e) {
      if (
        saved &&
        String(e).includes("系統憑證庫") &&
        !String(e).includes("找不到")
      ) {
        waiting.value = true;
        status.value = "等待系統憑證庫解鎖";
        retryVault = window.setTimeout(() => login("", true, true), 30000);
        return;
      }
      waiting.value = false;
      fail(e);
      if (automatic) await call("attention");
    } finally {
      busy.value = false;
      await refresh();
    }
  }
  type Verification = { verified: boolean; message: string; mode: Mode | null };
  const verifying = ref(false),
    applying = ref(false);
  function verification(result: Verification, sync: boolean, target: string) {
    if (result.mode) mode.value = result.mode;
    verifying.value = !result.verified;
    guardPaused.value = !sync || !result.verified;
    checked.value = new Date().toLocaleTimeString();
    const message =
      result.message +
      (result.verified
        ? sync
          ? " · 已同步目標"
          : " · 依選擇保留暫停"
        : " · 僅回讀，不重複寫入");
    if (guardStatus.value !== message) note(message);
    guardStatus.value = message;
    if (result.verified && sync) {
      settings.value.policy.target = plan.value.target = target;
      persist();
    }
  }
  async function init() {
    if (waiting.value) status.value = "正在連線";
    await setBoot();
    try {
      await listen<{ result: Verification; sync: boolean; target: string }>(
        "verification",
        ({ payload: v }) => {
          if (logged.value && verifying.value)
            verification(v.result, v.sync, v.target);
        },
      );
      await listen<{
        mode?: Mode;
        message: string;
        paused: boolean;
        changed: boolean;
      }>("guard", ({ payload: v }) => {
        if (!logged.value && !waiting.value) return;
        if (v.mode) mode.value = v.mode;
        guardPaused.value = v.paused;
        guardStatus.value = v.message;
        checked.value = new Date().toLocaleTimeString();
        if (v.changed) note(v.message);
      });
      await listen<string>("notice-error", (e) => note(e.payload));
      await listen("resumed", () => {
        if (logged.value && !paused.value) void refresh();
      });
      await listen<Info>("connected", async (e) => {
        if (!waiting.value) return;
        busy.value = true;
        try {
          await connected(e.payload);
        } finally {
          busy.value = false;
          await refresh();
        }
      });
      await listen<string>("stopped", (e) => {
        waiting.value = false;
        status.value = "尚未連線";
        fail(e.payload);
      });
      if (waiting.value && settings.value.auto && settings.value.remember)
        await login("", true, true);
    } catch (e) {
      waiting.value = false;
      fail("背景通訊初始化失敗 · " + e);
    }
  }
  void init();
  async function logout() {
    busy.value = true;
    epoch++;
    clearTimeout(retryVault);
    clearTimeout(timer);
    try {
      await call("logout");
      verifying.value = false;
      waiting.value = false;
      logged.value = false;
      guardStatus.value = "";
      checked.value = "";
      guardPaused.value = false;
      note("已中斷連線");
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
      if (op === "set") {
        const mask = draft.value,
          sync = syncTarget.value;
        applying.value = true;
        const result = await call<Verification>("set", { mask, sync });
        verification(result, sync, mask);
        return;
      }
      mode.value = await call<Mode>(
        op,
        op === "scan" ? Number(prefs.value.wait) || 18 : null,
      );
      pending.value = undefined;
      if (op === "recover") {
        guardPaused.value = true;
        guardStatus.value = "手動變更後暫停，儲存設定即可恢復";
        note(guardStatus.value);
      }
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
      if (op === "set") {
        note(String(e));
      }
      if (op === "scan") progress.value = "掃描中止 · 請檢查設定";
      try {
        pending.value = await call<Mode>("pending");
      } catch {
        error.value += " · 請重連確認";
      }
    } finally {
      applying.value = false;
      scanning.value = false;
      busy.value = false;
      await refresh(op !== "set" || verifying.value);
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
    settings,
    plan,
    remember,
    auto,
    waiting,
    boot,
    syncTarget,
    verifying,
    applying,
    guardStatus,
    guardPaused,
    checked,
    notes,
    setBoot,
    setAuto,
    forget,
    savePlan,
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
