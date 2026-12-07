import { LMStudioClient } from '@lmstudio/sdk';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync, spawnSync } from 'node:child_process';
import os from 'node:os';
import { inspect, isDeepStrictEqual } from 'node:util';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const appHome = process.env.SUPA_DEV_HOME || path.resolve(root, '../..');
const args = process.argv.slice(2);
const option = name => args.includes(name) ? args[args.indexOf(name) + 1] : undefined;
const unloadOnly = args.includes('--unload');
const estimateOnly = args.includes('--estimate-only');
const legacy = /^\d+$/.test(args[0] ?? ''); // old callers: `load-model.mjs 16384` means the editor
const role = legacy ? 'editor' : option('--role') ?? 'editor';
// The gateway unloads explicitly; the TTL only cleans up after a crashed session.
const idleTtlSeconds = role === 'task' ? 3600 : 60;
const nvidia = process.platform === 'win32' ? 'nvidia-smi.exe' : 'nvidia-smi';
const gpuAvailable = !unloadOnly && spawnSync(nvidia, ['--query-gpu=memory.free', '--format=csv,noheader,nounits'], { windowsHide: true, timeout: 10000 }).status === 0;
const unsupportedArchitecture = /unknown model architecture|unknown architecture|unsupported architecture/i;
class Refusal extends Error {} // expected stop; its message is the user-facing line
const output = path.join(root, 'output');
fs.mkdirSync(output, { recursive: true });
const client = new LMStudioClient({ baseUrl: 'ws://127.0.0.1:1234', verboseErrorMessages: true });
const summary = { role };
function readJson(file, fallback) {
  try { return JSON.parse(fs.readFileSync(file, 'utf8')); }
  catch (error) { if (error.code === 'ENOENT') return fallback; throw error; }
}
const editorEnabled = () => readJson(path.join(appHome, 'local-editor.json'), {}).enabled !== false;
const ratio = value => value === 'max' ? 1 : value === 'off' || value == null ? 0 : Number(value);
const keyOf = model => `${model.repository}/${model.filename}`;
const isModel = (info, key) => info.path === key || info.modelKey === key;
// shortcut: a load config that does not echo a field cannot be verified; accept it rather than unload every load. Tighten once real LM Studio output is known.
const echoed = (actual, expected) => actual === undefined || isDeepStrictEqual(actual, expected);
// Free VRAM (GiB) -> expert layers kept on CPU for a 40-layer MoE, linear between anchors.
const expertAnchors = [[24, 0], [16, 20], [12, 26], [8, 40]];
function cpuExpertLayersFor(freeGiB, expertLayers) {
  if (freeGiB >= 24) return 0;
  if (freeGiB <= 8) return expertLayers;
  const next = expertAnchors.findIndex(([gib]) => gib < freeGiB);
  const [[highGiB, highLayers], [lowGiB, lowLayers]] = [expertAnchors[next - 1], expertAnchors[next]];
  const layers = highLayers + (lowLayers - highLayers) * (highGiB - freeGiB) / (highGiB - lowGiB);
  return Math.min(expertLayers, Math.max(0, Math.round(layers * expertLayers / 40)));
}
function gpu() {
  if (!gpuAvailable) return { time: new Date().toISOString(), freeMiB: Number.MAX_SAFE_INTEGER, usedMiB: 0, totalMiB: 0, cpu: true };
  const raw = execFileSync(nvidia, ['--id=0', '--query-gpu=memory.total,memory.used,memory.free', '--format=csv,noheader,nounits'], { encoding: 'utf8', windowsHide: true }).trim();
  const [totalMiB, usedMiB, freeMiB] = raw.split(',').map(Number);
  if (![totalMiB, usedMiB, freeMiB].every(Number.isFinite)) throw new Refusal('Не удалось прочитать видеопамять NVIDIA. Загрузка отменена.');
  const sample = { time: new Date().toISOString(), totalMiB, usedMiB, freeMiB };
  fs.appendFileSync(path.join(output, 'vram.jsonl'), JSON.stringify(sample) + '\n');
  return sample;
}
function writeReport(report) {
  fs.writeFileSync(path.join(output, 'model-load.json'), JSON.stringify({ ...summary, ...report }, null, 2));
}
async function main() {
  const registry = JSON.parse(fs.readFileSync(path.join(root, 'config/local-models.json'), 'utf8'));
  const ours = info => registry.models.some(model => isModel(info, keyOf(model)));
  const foreign = 'Под именем local-coder загружена другая модель пользователя; ничего не выгружено.';
  const existing = (await client.llm.listLoaded()).find(m => m.identifier === registry.identifier);
  if (unloadOnly) {
    if (existing) {
      if (!ours(await existing.getModelInfo())) throw new Refusal(foreign);
      await existing.unload();
    }
    if ((await client.llm.listLoaded()).some(m => m.identifier === registry.identifier)) throw new Refusal('Локальная модель всё ещё загружена.');
    console.log('Local model is unloaded.');
    return;
  }
  const modelId = option('--model') || readJson(path.join(appHome, 'config.json'), {}).local_model || registry.default;
  const entry = registry.models.find(model => model.id === modelId);
  if (!entry) throw new Refusal(`Неизвестная локальная модель: ${modelId}. Выберите модель в настройках Supa Dev.`);
  const config = { ...registry, ...entry };
  const modelKey = keyOf(config);
  const expertLayers = config.expertLayers ?? 0;
  Object.assign(summary, { modelId, expertLayers, cpuExpertLayers: 0 });
  if (!['editor', 'task'].includes(role)) throw new Refusal('Роль локальной модели: editor или task.');
  const contexts = [config.editorContextLength, 32768, ...config.taskContextLengths];
  const contextLength = Number(legacy ? args[0] : option('--context') ?? (role === 'task' ? config.taskContextLengths[0] : config.editorContextLength));
  if (!contexts.includes(contextLength)) throw new Refusal(`Допустимый контекст локальной модели: ${contexts.join(', ')}.`);
  const automaticGpu = config.gpuOffload === 'auto';
  let gpuRatio = automaticGpu ? (gpuAvailable ? 1 : 0) : config.gpuOffload === 'max' ? 1 : Number(config.gpuOffload);
  if (!Number.isFinite(gpuRatio) || gpuRatio < 0 || gpuRatio > 1) throw new Refusal('gpuOffload в local-models.json: auto, max или число от 0 до 1.');
  if (!editorEnabled()) throw new Refusal('Локальная модель остановлена в Supa Dev.');
  const desired = {
    autoFit: false,
    gpu: { ratio: gpuRatio, mainGpu: 0, splitStrategy: 'favorMainGpu' },
    // LM Studio's internal heuristic silently reduced max to 60 layers.
    // Our full-load estimate, reserve and monitor below enforce the memory limit.
    gpuStrictVramCap: false,
    // shortcut: MTP drafting (registry mtpDepth) stays off until measured on real hardware; then set speculativeDraftMtp and speculativeDraftMaxTokens.
    speculativeDraftMtp: false,
    speculativeDraftSimple: false,
    contextLength,
    flashAttention: true,
    llamaKCacheQuantizationType: config.kvCache,
    llamaVCacheQuantizationType: config.kvCache,
    offloadKVCacheToGpu: gpuAvailable,
    maxParallelPredictions: 1,
    evalBatchSize: config.evalBatchSize,
    tryMmap: true,
    keepModelInMemory: false,
    // Model card flags `--lazy-mode on -ot per_layer_token_embd=CPU`: the n-gram table is read from disk on demand.
    ...config.lazyTables && { lazyMode: 'on', llamaCppArgumentsOverride: { enabled: true, disabledParameters: [],
      overrideParameters: [{ key: '-ot', value: 'per_layer_token_embd=CPU' }], excludeAllConfig: false } },
  };
  const compatible = actual => actual.contextLength >= contextLength && actual.flashAttention === true &&
    actual.gpuStrictVramCap === false && actual.speculativeDraftMtp === false &&
    actual.speculativeDraftSimple === false && actual.evalBatchSize === config.evalBatchSize &&
    actual.llamaKCacheQuantizationType === config.kvCache && actual.llamaVCacheQuantizationType === config.kvCache &&
    actual.maxParallelPredictions === 1 && echoed(actual.tryMmap, true) && echoed(actual.keepModelInMemory, false) &&
    (config.lazyTables ? echoed(actual.lazyMode, 'on') && echoed(actual.llamaCppArgumentsOverride, desired.llamaCppArgumentsOverride)
      : actual.llamaCppArgumentsOverride?.enabled !== true) &&
    (automaticGpu || actual.gpu?.ratio === gpuRatio || (gpuRatio === 1 && actual.gpu?.ratio === 'max'));
  if (existing) {
    const info = await existing.getModelInfo();
    if (!ours(info)) throw new Refusal(foreign);
    const actual = await existing.getLoadConfig();
    // A longer-lived task load also serves the editor; never shrink it to the editor size.
    if (isModel(info, modelKey) && compatible(actual) && info.ttlMs >= idleTtlSeconds * 1000) {
      const memory = gpu();
      const existingRatio = ratio(actual.gpu?.ratio);
      const canUpgrade = gpuAvailable && automaticGpu && existingRatio < 1 && memory.freeMiB >
        (config.residentBytes * (1 - existingRatio) / 1048576) + config.vramReserveMiB + config.computeBudgetMiB;
      if (memory.freeMiB >= config.vramReserveMiB && !canUpgrade) {
        summary.cpuExpertLayers = Math.round(ratio(actual.gpu?.numCpuExpertLayersRatio) * expertLayers);
        writeReport({ status: 'already-loaded', modelKey, actual, memory });
        console.log(`local-coder ready: model=${modelId}, role=${role}, context=${actual.contextLength}, CPU expert layers=${summary.cpuExpertLayers}/${expertLayers}; free VRAM=${memory.freeMiB} MiB.`);
        return;
      }
      if (!automaticGpu) throw new Refusal(`Осталось только ${memory.freeMiB} MiB видеопамяти. Освободите память GPU и повторите.`);
    }
    if (estimateOnly) throw new Refusal('Выгрузите local-coder перед оценкой другой конфигурации.');
    await existing.unload();
  }
  const memory = gpu();
  if (expertLayers) {
    summary.cpuExpertLayers = gpuAvailable ? cpuExpertLayersFor(memory.freeMiB / 1024, expertLayers) : expertLayers;
    desired.gpu.numCpuExpertLayersRatio = summary.cpuExpertLayers / expertLayers;
  }
  if (!gpuAvailable && os.freemem() < config.residentBytes + contextLength * config.kvBytesPerToken + 2 * 1024 ** 3) {
    throw new Refusal('Недостаточно свободной RAM для локальной модели. Освободите память и повторите.');
  }
  const lazyMiB = (config.sizeBytes - config.residentBytes) / 1048576;
  let estimate, estimateMiB, requiredMiB, lazyOverride;
  for (const candidate of automaticGpu && gpuAvailable ? [1, 0.9, 0.75, 0.5, 0.35, 0.25, 0] : [gpuRatio]) {
    gpuRatio = candidate;
    desired.gpu.ratio = candidate;
    estimate = await client.llm.estimateResourcesUsage(modelKey, desired, { deviceIdentifier: null });
    // Experts are at most all resident weights, so dropping the CPU expert share keeps this a lower bound.
    const gpuWeights = config.residentBytes * gpuRatio * (1 - (desired.gpu.numCpuExpertLayersRatio ?? 0));
    const lowerBoundMiB = Math.ceil((gpuWeights + contextLength * config.kvBytesPerToken) / 1048576) + config.computeBudgetMiB;
    estimateMiB = Math.ceil(estimate.memory.totalVramBytes / 1048576);
    if (!Number.isFinite(estimateMiB)) throw new Refusal('LM Studio не вернул оценку видеопамяти; загрузка отменена.');
    // LM Studio may count the lazily read table as resident although it stays on disk.
    lazyOverride = Boolean(config.lazyTables) && estimateMiB - lowerBoundMiB > lazyMiB;
    requiredMiB = (lazyOverride ? lowerBoundMiB : Math.max(estimateMiB, lowerBoundMiB)) + config.vramReserveMiB;
    if (memory.freeMiB >= requiredMiB && (estimate.passesGuardrails || lazyOverride)) break;
  }
  const report = { modelKey, contextLength, ttlSeconds: idleTtlSeconds, desired, estimate, requiredMiB, memory, status: 'estimated',
    ...lazyOverride && { lazyEstimateIgnoredMiB: estimateMiB } };
  writeReport(report);
  console.log(`VRAM: free=${memory.freeMiB} MiB, required with reserve=${requiredMiB} MiB, LM Studio estimate=${estimateMiB} MiB${lazyOverride ? ' (ignored: counts the lazy table)' : ''}.`);
  if (estimateOnly) return;
  if (memory.freeMiB < requiredMiB) throw new Refusal(`Не хватает видеопамяти: освободите ещё ${requiredMiB - memory.freeMiB} MiB. Модель не загружена.`);
  if (!estimate.passesGuardrails && !lazyOverride) throw new Refusal('LM Studio не пропустил загрузку по ограничениям памяти. Модель не загружена.');
  const abort = new AbortController();
  const timer = setInterval(() => {
    try {
      if (!editorEnabled()) abort.abort(new Refusal('Локальная модель остановлена в Supa Dev.'));
      if (gpu().freeMiB < config.vramReserveMiB) abort.abort(new Refusal('Видеопамять закончилась во время загрузки. Модель не загружена.'));
    } catch (error) { abort.abort(error); }
  }, 1000);
  let model;
  try {
    model = await client.llm.load(modelKey, { identifier: config.identifier, deviceIdentifier: null, config: desired, ttl: idleTtlSeconds, signal: abort.signal, verbose: false });
  } catch (error) {
    writeReport({ ...report, status: 'load-failed', error: inspect(error, { depth: 8 }), after: gpu() });
    throw abort.signal.aborted ? abort.signal.reason : error;
  } finally { clearInterval(timer); }
  const actual = await model.getLoadConfig();
  const after = gpu();
  if (!editorEnabled() || !compatible(actual) || after.freeMiB < config.vramReserveMiB) {
    await model.unload();
    writeReport({ ...report, status: 'rejected-after-load', actual, after });
    throw new Refusal('Фактическая конфигурация или свободная видеопамять не прошли проверку. Модель выгружена.');
  }
  writeReport({ ...report, status: 'loaded', actual, after });
  console.log(`local-coder loaded: model=${modelId}, role=${role}, context=${contextLength}, TTL=${idleTtlSeconds}s, GPU=${gpuRatio}, CPU expert layers=${summary.cpuExpertLayers}/${expertLayers}, FA=true, KV=${config.kvCache}, parallel=1; free VRAM=${after.freeMiB} MiB.`);
}
main().then(() => process.exit(0)).catch(error => {
  const details = inspect(error, { depth: 8 });
  fs.writeFileSync(path.join(output, 'model-load-error.log'), details);
  // The launcher shows the last stderr line to the user: keep it one Russian line.
  console.error(unsupportedArchitecture.test(details)
    ? 'Движок LM Studio не поддерживает архитектуру этой модели (нужен llama.cpp b12969 или новее). Обновите движок: lms runtime update llama.cpp, либо обновите LM Studio.'
    : error instanceof Refusal ? error.message : `Ошибка LM Studio: ${String(error?.message ?? error).trim().split('\n')[0]}`);
  process.exit(1);
});
