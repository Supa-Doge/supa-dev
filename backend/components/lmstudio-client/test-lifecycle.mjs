// Execute the real loader against an in-memory SDK. Never contact LM Studio or a GPU.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inspect, isDeepStrictEqual } from 'node:util';
import { createContext, SourceTextModule, SyntheticModule } from 'node:vm';

const source = fs.readFileSync(new URL('./load-model.mjs', import.meta.url), 'utf8');
const registry = JSON.parse(fs.readFileSync(new URL('../../config/local-models.json', import.meta.url), 'utf8'));
const keyOf = id => { const model = registry.models.find(m => m.id === id); return `${model.repository}/${model.filename}`; };
const qwen4 = 'qwen4-35b-a3b-mix33', dense = 'huihui-qwen3.8-27b';
const architecture = 'Движок LM Studio не поддерживает архитектуру этой модели (нужен llama.cpp b12969 или новее). Обновите движок: lms runtime update llama.cpp, либо обновите LM Studio.';
const plain = value => JSON.parse(JSON.stringify(value)); // objects from the vm realm have foreign prototypes

async function scenario({ args = ['16384'], existing = null, settings = {}, freeMiB = null, estimateBytes = 0, guardrails = true, loadError = null, paused = false, stopDuringLoad = false, stopAfterLoad = false } = {}) {
  const events = [], errors = [];
  let loaded = Boolean(existing), options, loadKey, report, timer;
  let finish;
  const done = new Promise(resolve => { finish = resolve; });
  const handle = {
    identifier: registry.identifier,
    getModelInfo: async () => options ? { path: loadKey, ttlMs: options.ttl * 1000 } : { path: existing.path, ttlMs: existing.ttlMs ?? null },
    getLoadConfig: async () => options?.config ?? existing?.config ?? {},
    unload: async () => { events.push('unload'); loaded = false; },
  };
  const context = createContext({
    AbortController,
    console: { log() {}, error(message) { errors.push(message); } },
    process: { platform: 'win32', argv: ['node', 'loader', ...args], env: {}, exit(code) { finish(code); } },
    setInterval(fn) { timer = fn; return 1; }, clearInterval() {},
  });
  const modules = {
    '@lmstudio/sdk': { LMStudioClient: class {
      llm = {
        listLoaded: async () => loaded ? [handle] : [],
        estimateResourcesUsage: async () => ({ passesGuardrails: guardrails, memory: { totalVramBytes: estimateBytes } }),
        load: async (key, opts) => {
          events.push('load'); options = opts; loadKey = key;
          if (loadError) throw new Error(loadError);
          if (stopDuringLoad) { paused = true; timer(); }
          if (opts.signal.aborted) throw new Error('synthetic load cancelled');
          loaded = true;
          if (stopAfterLoad) paused = true;
          return handle;
        },
      };
    } },
    'node:fs': { default: {
      readFileSync(filename) {
        return JSON.stringify(filename.endsWith('local-models.json') ? registry : filename.endsWith('config.json') ? settings : { enabled: !paused });
      },
      writeFileSync(filename, data) { if (filename.endsWith('model-load.json')) report = JSON.parse(data); },
      mkdirSync() {}, appendFileSync() {},
    } },
    'node:path': { default: path },
    'node:url': { fileURLToPath },
    'node:child_process': {
      spawnSync() { events.push('gpu-query'); return { status: freeMiB === null ? 1 : 0 }; },
      execFileSync() {
        if (freeMiB === null) throw new Error('No real GPU commands allowed');
        return `24576, ${24576 - freeMiB}, ${freeMiB}\n`;
      },
    },
    'node:os': { default: { freemem: () => 128 * 1024 ** 3 } },
    'node:util': { inspect, isDeepStrictEqual },
  };
  const module = new SourceTextModule(source, { context, initializeImportMeta(meta) { meta.url = new URL('./load-model.mjs', import.meta.url).href; } });
  await module.link(specifier => {
    const exports = modules[specifier];
    assert.ok(exports, `Unexpected import: ${specifier}`);
    return new SyntheticModule(Object.keys(exports), function () {
      for (const [key, value] of Object.entries(exports)) this.setExport(key, value);
    }, { context });
  });
  await module.evaluate();
  const code = await done;
  return { events, errors, code, options, loadKey, loaded, report };
}

const ours = { path: keyOf(dense), ttlMs: 60000 };
const foreign = { path: 'other/model.gguf' };
let passed = 0;
const check = async (name, run) => { await run(); passed++; };

await check('unload ours', async () => {
  const result = await scenario({ args: ['--unload'], existing: ours });
  assert.equal(result.code, 0);
  assert.deepEqual(result.events, ['unload']);
  assert.equal(result.loaded, false);
});
await check('unload nothing', async () => {
  const result = await scenario({ args: ['--unload'] });
  assert.equal(result.code, 0);
  assert.deepEqual(result.events, []);
});
await check('unload keeps a foreign model', async () => {
  const result = await scenario({ args: ['--unload'], existing: foreign });
  assert.equal(result.code, 1);
  assert.deepEqual(result.events, []);
  assert.equal(result.loaded, true);
});
await check('legacy editor load', async () => {
  const result = await scenario();
  assert.equal(result.code, 0);
  assert.equal(result.options.ttl, 60);
  assert.equal(result.loadKey, keyOf(registry.default));
  assert.equal(result.report.role, 'editor');
  assert.equal(result.report.modelId, registry.default);
});
await check('incompatible load is replaced', async () => {
  const result = await scenario({ existing: ours });
  assert.equal(result.code, 0);
  assert.deepEqual(result.events, ['gpu-query', 'unload', 'load']);
  assert.equal(result.options.ttl, 60);
});
await check('paused', async () => {
  const result = await scenario({ paused: true });
  assert.equal(result.code, 1);
  assert.ok(!result.events.includes('load'));
});
await check('stop during load', async () => {
  const result = await scenario({ stopDuringLoad: true });
  assert.equal(result.code, 1);
  assert.equal(result.options.signal.aborted, true);
  assert.equal(result.loaded, false);
  assert.equal(result.errors.at(-1), 'Локальная модель остановлена в Supa Dev.');
});
await check('stop after load', async () => {
  const result = await scenario({ stopAfterLoad: true });
  assert.equal(result.code, 1);
  assert.equal(result.loaded, false);
  assert.ok(result.events.includes('unload'));
});
await check('MoE expert layers follow free VRAM anchors', async () => {
  for (const [gib, layers] of [[30, 0], [24, 0], [20, 10], [16, 20], [12, 26], [10, 33], [8, 40], [4, 40]]) {
    const result = await scenario({ args: ['--model', qwen4], freeMiB: gib * 1024 });
    assert.equal(result.code, 0, `${gib} GiB: ${result.errors}`);
    assert.equal(result.report.cpuExpertLayers, layers, `${gib} GiB`);
    assert.equal(result.report.expertLayers, 40);
    assert.equal(result.options.config.gpu.numCpuExpertLayersRatio, layers / 40);
  }
  const dense24 = await scenario({ args: ['--model', dense], freeMiB: 24 * 1024 });
  assert.equal(dense24.code, 0);
  assert.equal(dense24.report.cpuExpertLayers, 0);
  assert.equal(dense24.options.config.gpu.numCpuExpertLayersRatio, undefined);
});
await check('model switch unloads only our registry model', async () => {
  let result = await scenario({ args: ['--model', qwen4], existing: ours });
  assert.equal(result.code, 0);
  assert.deepEqual(result.events, ['gpu-query', 'unload', 'load']);
  assert.equal(result.loadKey, keyOf(qwen4));
  result = await scenario({ args: ['--model', qwen4], existing: foreign });
  assert.equal(result.code, 1);
  assert.ok(!result.events.includes('unload') && !result.events.includes('load'));
  assert.equal(result.loaded, true);
  assert.match(result.errors.at(-1), /другая модель пользователя/);
  result = await scenario({ settings: { local_model: 'qwen4-35b-a3b-mix31' } });
  assert.equal(result.loadKey, keyOf('qwen4-35b-a3b-mix31'));
});
await check('task TTL and reuse by the editor', async () => {
  const task = await scenario({ args: ['--role', 'task', '--context', '65536'] });
  assert.equal(task.code, 0);
  assert.equal(task.options.ttl, 3600);
  assert.equal(task.report.role, 'task');
  const taskLoad = { path: keyOf(registry.default), ttlMs: 3600000, config: task.options.config };
  let result = await scenario({ existing: taskLoad });
  assert.equal(result.code, 0);
  assert.deepEqual(result.events, ['gpu-query']);
  const editor = await scenario();
  result = await scenario({ args: ['--role', 'task', '--context', '65536'], existing: { ...ours, config: editor.options.config } });
  assert.deepEqual(result.events, ['gpu-query', 'unload', 'load']);
  assert.equal(result.options.config.contextLength, 65536);
});
await check('lazy flags only for lazy-table models', async () => {
  const lazy = (await scenario({ args: ['--model', qwen4] })).options.config;
  assert.equal(lazy.lazyMode, 'on');
  assert.deepEqual(plain(lazy.llamaCppArgumentsOverride), { enabled: true, disabledParameters: [], overrideParameters: [{ key: '-ot', value: 'per_layer_token_embd=CPU' }], excludeAllConfig: false });
  const plainConfig = (await scenario({ args: ['--model', dense] })).options.config;
  assert.equal(plainConfig.lazyMode, undefined);
  assert.equal(plainConfig.llamaCppArgumentsOverride, undefined);
  for (const config of [lazy, plainConfig]) {
    assert.equal(config.tryMmap, true);
    assert.equal(config.keepModelInMemory, false);
    assert.equal(config.speculativeDraftMtp, false);
  }
});
await check('lazy table in LM Studio estimate does not block', async () => {
  const oversized = { freeMiB: 24 * 1024, estimateBytes: 40e9, guardrails: false };
  let result = await scenario({ args: ['--model', qwen4], ...oversized });
  assert.equal(result.code, 0, String(result.errors));
  assert.equal(result.report.lazyEstimateIgnoredMiB, Math.ceil(40e9 / 1048576));
  result = await scenario({ args: ['--model', dense], ...oversized });
  assert.equal(result.code, 1);
  assert.ok(!result.events.includes('load'));
});
await check('context limits', async () => {
  let result = await scenario({ args: ['--role', 'task', '--context', '131072'] });
  assert.equal(result.code, 0);
  assert.equal(result.options.config.contextLength, 131072);
  result = await scenario({ args: ['--role', 'task', '--context', '100000'] });
  assert.equal(result.code, 1);
  assert.match(result.errors.at(-1), /^Допустимый контекст/);
});
await check('unknown architecture', async () => {
  const result = await scenario({ args: ['--model', qwen4], loadError: 'Failed to load model.\n  error loading model: unknown model architecture: qwen4moe' });
  assert.equal(result.code, 1);
  assert.equal(result.errors.at(-1), architecture);
  const other = await scenario({ loadError: 'Something broke.\nstack' });
  assert.equal(other.errors.at(-1), 'Ошибка LM Studio: Something broke.');
});
console.log(`${passed} loader lifecycle scenarios passed (SDK, files and GPU fully mocked).`);
