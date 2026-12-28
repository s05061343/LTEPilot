<script setup lang="ts">
import { ref, watch, onMounted, computed } from "vue";
import { usePilot, bands, label, metrics, all } from "./usePilot";
import { init, use, type ECharts } from "echarts/core";
import { LineChart } from "echarts/charts";
import { GridComponent, TooltipComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import { Toggle } from "reka-ui";
use([LineChart, GridComponent, TooltipComponent, CanvasRenderer]);
const p = usePilot(),
  pw = ref(""),
  metric = ref("rsrp"),
  el = ref<HTMLDivElement>(),
  dialog = ref<HTMLDialogElement>(),
  action = ref<"scan" | "set" | "recover">("set");
let chart: ECharts;
const network = computed(() => {
  const code = String(p.latest?.network ?? "").trim();
  if (code === "19" || code === "101") return "LTE (4G)";
  if (code === "1011") return "4G+";
  return code ? "未知（代碼 " + code + "）" : "—";
});
function band(b?: string) {
  return b ? "B" + String(b).replace(/^B/i, "") : "—";
}
function display(x: unknown) {
  return String(x ?? "—").replace(/dBm?|MHz/gi, "");
}
function plot() {
  if (!chart) return;
  const data = p.samples
    .filter((v) => Date.now() - v.time < 180000)
    .map((v) => [
      v.time,
      Number(String(v[metric.value] ?? "").match(/-?[0-9.]+/)?.[0] ?? NaN),
    ]);
  chart.setOption({
    animation: false,
    grid: { top: 12, bottom: 30, left: 44, right: 32 },
    tooltip: { trigger: "axis", renderMode: "richText" },
    xAxis: { type: "time", axisLabel: { color: "#9faec1" }, splitNumber: 4 },
    yAxis: {
      type: "value",
      scale: true,
      axisLabel: { color: "#9faec1" },
      splitLine: { lineStyle: { color: "#29384a", type: "dashed" } },
    },
    series: [
      {
        data,
        type: "line",
        name: metric.value.toUpperCase(),
        showSymbol: data.length < 3,
        color: "#55dfc4",
        areaStyle: { opacity: 0.1 },
      },
    ],
  });
}
onMounted(() => {
  chart = init(el.value!);
  new ResizeObserver(() => chart.resize()).observe(el.value!);
  plot();
});
watch([() => p.samples, metric], plot);
function confirm(op: typeof action.value) {
  action.value = op;
  dialog.value?.showModal();
}
function login() {
  p.login(pw.value);
  pw.value = "";
}
const selected = (b: number) =>
  p.draft !== all && !!(BigInt("0x" + p.draft) & (1n << BigInt(b - 1)));
function scanState(b: number) {
  const v = p.rows[b];
  if (!v) return "—";
  if (v.error) return v.error;
  return v.sample
    ? band(v.sample.band) === "B" + b
      ? "頻段符合"
      : "未確認"
    : "掃描中";
}
</script>
<template>
  <header>
    <strong><em>▂▄▆█</em>　LTEPilot</strong
    ><small>B525s-65a　 /　 {{ p.prefs.addr }}</small
    ><button v-if="p.logged" :disabled="p.busy" @click="p.logout">
      中斷連線</button
    ><small v-else-if="!p.waiting">尚未連線</small>
  </header>
  <form v-if="!p.logged && !p.waiting" class="line row" @submit.prevent="login">
    <label
      >路由器網址<input
        :disabled="p.busy"
        v-model.trim="p.prefs.addr"
        required
        type="url" /></label
    ><label
      >帳號<input
        required
        :disabled="p.busy"
        v-model.trim="p.prefs.user" /></label
    ><label
      >密碼<input
        v-model="pw"
        :disabled="p.busy"
        required
        type="password"
        autocomplete="off" /></label
    ><button class="primary" :disabled="p.busy">
      {{ p.busy ? "連線中…" : "登入" }}
    </button>
  </form>
  <div class="line options">
    <template v-if="!p.logged && !p.waiting">
      <label
        ><input type="checkbox" :disabled="p.busy" v-model="p.remember" />
        記住密碼</label
      >
      <label
        ><input
          type="checkbox"
          :disabled="!p.remember || p.busy"
          :checked="p.remember && p.auto"
          @change="
            p.settings.remember
              ? p.setAuto(($event.target as HTMLInputElement).checked)
              : (p.auto = ($event.target as HTMLInputElement).checked)
          "
        />
        啟動時自動登入</label
      >
      <button
        v-if="p.settings.remember"
        :disabled="p.busy"
        @click="p.login('', true)"
      >
        使用已存密碼
      </button>
    </template>
    <label v-if="p.logged && p.settings.remember"
      ><input
        type="checkbox"
        :disabled="p.busy"
        :checked="p.settings.auto"
        @change="p.setAuto(($event.target as HTMLInputElement).checked)"
      />
      啟動時自動登入</label
    >
    <button
      v-if="p.settings.remember && !p.waiting"
      :disabled="p.busy"
      @click="p.forget"
    >
      忘記密碼
    </button>
    <label
      ><input
        type="checkbox"
        :checked="p.boot"
        @change="p.setBoot(($event.target as HTMLInputElement).checked)"
      />
      開機後登入桌面時啟動至系統匣</label
    >
    <template v-if="p.waiting"
      ><em>{{ p.status }}…</em
      ><button :disabled="p.busy" @click="p.logout">停止等待</button></template
    >
  </div>
  <details class="watcher">
    <summary>
      頻段守護　<em>{{
        p.logged
          ? p.scanning
            ? "掃描中，守護暫停"
            : p.applying
              ? "套用中"
              : p.verifying
                ? "等待回讀"
                : p.guardPaused
                  ? "已暫停"
                  : p.settings.policy.monitor
                    ? "監測中"
                    : p.settings.policy.startup
                      ? "登入時套用"
                      : "未啟用"
          : "未連線"
      }}</em
      >　{{ label(p.settings.policy.target) }}　<small
        >{{ p.checked }} {{ p.guardStatus }}</small
      >
    </summary>
    <p v-if="p.verifying">正在確認後續讀值。儲存守護設定會取消本次等待。</p>
    <fieldset :disabled="!p.logged || p.busy || !!p.pending">
      <div class="options">
        <label
          ><input type="checkbox" v-model="p.plan.startup" /> 登入時套用</label
        >
        <label
          ><input type="checkbox" v-model="p.plan.monitor" /> 定期監測</label
        >
        <label
          ><input
            type="checkbox"
            v-model="p.plan.repair"
            :disabled="!p.plan.monitor"
          />
          偏離時自動修復</label
        >
        <label
          ><input type="checkbox" v-model="p.plan.notify" /> 桌面通知</label
        >
        <label
          >每
          <input
            type="number"
            min="10"
            max="3600"
            v-model.number="p.plan.seconds"
          />
          秒</label
        >
      </div>
      <div class="options">
        <strong style="font-size: 15px">守護目標</strong>
        <select aria-label="守護目標" v-model="p.plan.target">
          <option
            v-for="m in [...new Set([...p.presets, p.plan.target, all])]"
            :key="m"
            :value="m"
          >
            {{ label(m) }}
          </option>
        </select>
        <button :disabled="p.draft === '0'" @click="p.plan.target = p.draft">
          帶入目前選擇
        </button>
        <button class="primary" @click="p.savePlan">
          {{ p.guardPaused ? "儲存並恢復守護" : "儲存守護設定" }}
        </button>
      </div>
    </fieldset>
    <small
      >登入時套用會在下次登入生效。啟用自動修復後會立即比對，必要時寫入 LTE
      only，可能短暫斷線。連續修復失敗三次會暫停。</small
    >
  </details>
  <details class="watcher">
    <summary>
      登入與修復紀錄　<small>{{
        p.notes.length ? p.notes.length + " 筆" : "尚無紀錄"
      }}</small>
    </summary>
    <div style="max-height: 180px; overflow: auto">
      <div v-for="(n, i) in p.notes" :key="i">{{ n }}</div>
    </div>
  </details>

  <div class="line">
    <h1>連線總覽</h1>
    <span :title="'CurrentNetworkType = ' + (p.latest?.network || '—')"
      >目前主頻　<em>{{ band(p.latest?.band) }}</em
      >　 ·　網路　{{ network }}　 ·　副載波　未知</span
    >
  </div>
  <div role="status" v-if="p.applying" class="warn">
    比對現有設定並確認寫入中，請稍候…
  </div>
  <div role="alert" v-else-if="p.verifying" class="warn">
    等待確認 · {{ p.guardStatus }}
  </div>
  <div role="alert" v-if="p.error" class="warn">{{ p.error }}</div>
  <div v-if="p.pending" class="warn line">
    前次掃描尚未還原　{{ label(p.pending.LTEBand)
    }}<button :disabled="p.busy" @click="confirm('recover')">重試還原</button>
  </div>
  <main>
    <section>
      <div class="line">
        <h2>訊號趨勢</h2>
        <small :class="{ warn: p.stale }">{{
          p.scanning ? "掃描期間暫停監控" : p.status
        }}</small>
      </div>
      <div class="metrics">
        <button
          v-for="m in metrics"
          :key="m"
          :class="{ on: metric === m }"
          @click="metric = m"
        >
          {{ m.toUpperCase() }}<b>{{ display(p.latest?.[m]) }}</b
          >{{ ["rsrp", "rssi"].includes(m) ? "dBm" : "dB" }}
        </button>
      </div>
      <div class="relative">
        <div ref="el" style="height: 168px"></div>
        <small
          v-if="!p.samples.length"
          class="absolute inset-0 flex items-center justify-center"
          >{{ p.logged ? "等待訊號資料" : "登入後顯示最近 3 分鐘訊號" }}</small
        >
      </div>
      <div class="line row">
        <small
          >Cell ID　<em>{{ p.latest?.cell_id || "—" }}</em></small
        ><small
          >PCI　<em>{{ p.latest?.pci || "—" }}</em></small
        ><small
          >下行頻寬　<em>{{ p.latest?.dlbandwidth || "—" }}</em></small
        >
      </div>
      <small class="break-all"
        >MCS　{{
          p.latest?.mcs ||
          [p.latest?.mcsDownCarrier1Code0, p.latest?.mcsDownCarrier1Code1]
            .filter(Boolean)
            .join(" / ") ||
          "—"
        }}</small
      >
      <div class="line row">
        <label
          >更新間隔
          <input
            v-model.number="p.prefs.interval"
            type="number"
            min="1"
            max="60"
          />
          秒</label
        ><button :disabled="!p.logged || p.busy" @click="p.paused = !p.paused">
          {{ p.paused ? "繼續" : "暫停" }}</button
        ><button :disabled="!p.logged || p.busy" @click="p.refresh(true)">
          立即更新</button
        ><button :disabled="!p.logged || p.busy" @click="p.save(false)">
          歷史 CSV
        </button>
      </div>
    </section>
    <section>
      <div class="line">
        <h2>頻段控制</h2>
        <small>模式 {{ p.mode?.NetworkMode || "—" }}</small>
      </div>
      <p>
        最近回讀　<em>{{ label(p.mode?.LTEBand) }}</em> <br /><small
          >NetworkBand {{ p.mode?.NetworkBand || "—" }}　·　LTEBand
          {{ p.mode?.LTEBand || "—" }}</small
        >
      </p>
      <div id="bands">
        <Toggle
          v-for="(b, i) in bands"
          :key="b"
          :model-value="selected(b)"
          :class="{ on: selected(b) }"
          :disabled="p.busy"
          @update:model-value="p.toggle(b)"
          >B{{ b }}<small>{{ [2100, 1800, 2600, 900, 700][i] }}</small></Toggle
        >
      </div>
      <div class="line">
        <label for="preset">常用組合</label
        ><button
          :disabled="p.busy || p.draft === '0' || p.draft === all"
          @click="p.favorite"
        >
          {{
            p.prefs.favorites.includes(p.draft) ? "★ 取消收藏" : "☆ 收藏組合"
          }}
        </button>
      </div>
      <select
        id="preset"
        :value="p.presets.includes(p.draft) ? p.draft : ''"
        :disabled="p.busy"
        @change="p.draft = ($event.target as HTMLSelectElement).value"
      >
        <option value="" disabled>
          {{ p.draft === all ? "全部 LTE" : "自訂頻段" }}
        </option>
        <option v-for="v in p.presets" :key="v" :value="v">
          {{ p.prefs.favorites.includes(v) ? "★ " : "" }}{{ label(v) }}
        </option>
      </select>
      <div class="line row">
        <small>待套用 LTEBand</small><code>{{ p.draft }}</code>
      </div>
      <p>
        套用後切換至 LTE only。多選只限制可用頻段，實際載波組合由路由器決定。
      </p>
      <div class="line">
        <button :disabled="p.busy" @click="p.draft = all">選擇全部 LTE</button
        ><button
          class="primary"
          :disabled="p.locked || p.verifying || p.draft === '0'"
          @click="confirm('set')"
        >
          套用變更
        </button>
      </div>
    </section>
    <section class="wide" id="scanPanel">
      <div class="line">
        <h2>
          逐頻掃描　<small aria-live="polite">{{ p.progress }}</small>
        </h2>
        <label
          >每頻等待
          <input
            v-model.number="p.prefs.wait"
            :disabled="p.busy"
            type="number"
            min="5"
            max="120"
          />
          秒</label
        ><button
          :disabled="p.busy || !Object.keys(p.rows).length"
          @click="p.save(true)"
        >
          掃描 CSV</button
        ><button v-if="p.scanning" @click="p.cancel">取消並還原</button
        ><button
          v-else
          :disabled="p.locked || p.verifying"
          @click="confirm('scan')"
        >
          開始掃描
        </button>
      </div>
      <p>掃描時可能暫時斷線。結束或取消後會回讀原設定，確認還原結果。</p>
      <table>
        <thead>
          <tr>
            <th>頻段</th>
            <th>狀態</th>
            <th>實際</th>
            <th>Cell ID</th>
            <th>RSRP (dBm)</th>
            <th>RSRQ (dB)</th>
            <th>SINR (dB)</th>
            <th>頻寬</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="b in bands" :key="b">
            <td>B{{ b }}</td>
            <td>{{ scanState(b) }}</td>
            <td>{{ band(p.rows[b]?.sample?.band) }}</td>
            <td
              v-for="k in ['cell_id', 'rsrp', 'rsrq', 'sinr', 'dlbandwidth']"
              :key="k"
            >
              {{
                k === "dlbandwidth"
                  ? p.rows[b]?.sample?.[k] || "—"
                  : display(p.rows[b]?.sample?.[k])
              }}
            </td>
          </tr>
        </tbody>
      </table>
    </section>
  </main>
  <footer>
    <small>關閉視窗會保留在系統匣　·　勾選記住密碼後使用系統憑證庫</small
    ><small>LTEPilot 1.1.2</small>
  </footer>
  <dialog ref="dialog">
    <h2>
      {{
        action === "scan"
          ? "開始逐頻掃描"
          : action === "set"
            ? "套用 LTE only 頻段"
            : "還原原網路設定"
      }}
    </h2>
    <p>
      {{
        action === "scan"
          ? "依序測試 B1、B3、B7、B8、B28，結束後還原原設定。"
          : label(p.mode?.LTEBand) +
            " → " +
            label(action === "recover" ? p.pending?.LTEBand : p.draft)
      }}
    </p>
    <label v-if="action === 'set'"
      ><input type="checkbox" v-model="p.syncTarget" />
      同步更新守護目標（取消勾選會暫停本次守護）</label
    >
    <p>切換期間連線可能中斷。</p>
    <div class="line">
      <button @click="dialog?.close()">取消</button
      ><button
        class="primary"
        @click="
          dialog?.close();
          p.change(action);
        "
      >
        確認
      </button>
    </div>
  </dialog>
</template>
