"""Native Qwen Code launcher for the gateway, cloud and local modes."""
import argparse
import hashlib
import importlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import runtime
if not hasattr(runtime, 'selected_model'):
    # An older, still-active gateway imports this file after an app update with its previous runtime in memory.
    importlib.reload(runtime)

ROOT = runtime.ROOT
GATEWAY = runtime.gateway_config()
GATEWAY_URL = f'http://127.0.0.1:{GATEWAY["port"]}'
read, save = runtime.read, runtime.save
FLAGS = runtime.FLAGS

def programs():
    node, cli = runtime.qwen_programs()
    return runtime.lm_program(), '', node, cli

def environment(mode='gateway'):
    return runtime.environment()

def configure():
    env = environment()
    profile = Path(env['QWEN_HOME'])
    path = profile / 'settings.json'
    if path.exists():
        config = read(path)
    else:
        config = read(Path.home() / '.qwen/settings.json')
        config.pop('env', None)
    mode, cloud, base = runtime.mode(), runtime.provider(), GATEWAY_URL + '/v1'
    model, names = (GATEWAY['localModel'], [GATEWAY['localModel']]) if mode == 'local' else (cloud['model'], cloud['models'])
    providers = config.setdefault('modelProviders', {}).setdefault('openai', [])
    # Drop this gateway's entries of another mode or provider; entries of other servers stay.
    providers[:] = [item for item in providers if item.get('baseUrl') != base or item.get('id') in names]
    by_id = {item.get('id'): item for item in providers}
    for name in names:
        if name not in by_id:
            item = {'id': name, 'name': name, 'generationConfig': {'contextWindowSize': 1000000}}
            providers.append(item)
        else:
            item = by_id[name]
        # The session token is the only credential Qwen Code gets; real keys stay in the gateway.
        item.update(baseUrl=base, envKey='OPENAI_API_KEY')
    if mode == 'local':
        item['name'] = runtime.selected_model()['title']
        item.setdefault('generationConfig', {})['contextWindowSize'] = runtime.settings().get('local_context', 65536)
    selected = {'mode': mode, 'provider': cloud['id'], 'model': model, 'baseUrl': base}
    # Apply the desktop selection only when it changes. Native /model choices persist.
    stamp = runtime.HOME / 'qwen-selection.json'
    if read(stamp) != selected or not config.get('model', {}).get('name'):
        config.setdefault('security', {}).setdefault('auth', {})['selectedType'] = 'openai'
        config.setdefault('model', {}).update(name=selected['model'], baseUrl=selected['baseUrl'])
    save(path, config)
    save(stamp, selected)
    save(ROOT / 'config/gateway.runtime.json', GATEWAY)
    for folder in ('projects', 'scripts', 'temp', 'output', 'cache/npm', 'cache/pip', 'cache/uv'):
        (runtime.workspace() / folder).mkdir(parents=True, exist_ok=True)

def gateway_request(path, token=None, data=None, timeout=10):
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    request = urllib.request.Request(GATEWAY_URL + path, json.dumps(data).encode() if data is not None else None, headers)
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=timeout) as response:
        return json.load(response)

def ensure_gateway():
    configure()
    key_path = ROOT / 'config/gateway-control.key'
    if not key_path.exists():
        key_path.write_text(secrets.token_urlsafe(48), encoding='ascii')
        if not runtime.WIN:
            key_path.chmod(0o600)
    key = key_path.read_text('ascii').strip()
    expected = hashlib.sha256((ROOT / 'components/gateway/server.py').read_bytes()).hexdigest()
    try:
        health = gateway_request('/health')
    except (OSError, urllib.error.URLError):
        health = None
    if health:
        if health.get('service') != 'qwen-work-gateway' or health.get('runtimeRoot') != str(ROOT):
            raise RuntimeError(f'Порт {GATEWAY["port"]} занят другим шлюзом. Измените порт в Supa Dev.')
        if health.get('build') == expected:
            return key
        try:
            gateway_request('/admin/shutdown', key, {})
        except urllib.error.HTTPError as error:
            if error.code == 409:
                # Existing sessions keep their active stream; update at the next idle launch.
                return key
            raise
        for _ in range(40):
            try:
                gateway_request('/health', timeout=1)
            except (OSError, urllib.error.URLError):
                break
            time.sleep(0.1)
    log_path = ROOT / 'output/gateway-server.log'
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with log_path.open('a', encoding='utf-8') as log:
        process = subprocess.Popen([sys.executable, '-u', str(ROOT / 'components/gateway/server.py'),
                                    '--config', str(ROOT / 'config/gateway.runtime.json')],
                                   env=environment(), cwd=ROOT, stdout=log, stderr=log,
                                   creationflags=FLAGS, start_new_session=not runtime.WIN)
    save(ROOT / 'output/gateway-process.json', {'pid': process.pid, 'script': str(ROOT / 'components/gateway/server.py')})
    for _ in range(80):
        try:
            health = gateway_request('/health', timeout=1)
            if health.get('build') == expected and health.get('runtimeRoot') == str(ROOT):
                return key
        except (OSError, urllib.error.URLError):
            pass
        if process.poll() is not None:
            break
        time.sleep(0.15)
    raise RuntimeError('Шлюз не запустился. Откройте журнал в Supa Dev.')

def ensure_server(paths=None, env=None):
    lms = runtime.lm_program()
    result = runtime.run([lms, 'daemon', 'up'], timeout=120)
    if result.returncode:
        raise RuntimeError('Не удалось запустить LM Studio runtime: ' + result.stderr[-500:])
    result = runtime.run([lms, 'server', 'start', '--port', '1234', '--bind', '127.0.0.1'], timeout=90)
    if result.returncode and 'already' not in (result.stdout + result.stderr).lower():
        raise RuntimeError('Не удалось запустить локальный API LM Studio: ' + result.stderr[-500:])

def update_engine(model):
    """The model needs a recent llama.cpp; refresh it at most once a week. Failures never block loading."""
    stamp = runtime.HOME / 'llama-cpp-update.json'
    checked = read(stamp)
    if time.time() - checked.get(model['id'], 0) < 7 * 86400:
        return
    save(stamp, {**checked, model['id']: time.time()})
    try:
        result = runtime.run([runtime.lm_program(), 'runtime', 'update', 'llama.cpp', '-y'], timeout=900)
        detail = '' if result.returncode == 0 else (result.stderr.strip() or result.stdout.strip())[-300:]
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        detail = str(error)
    if detail:
        print('Supa Dev: не удалось обновить движок llama.cpp в LM Studio: ' + detail, file=sys.stderr, flush=True)

def ensure_model(paths=None, env=None, context=None, role='editor'):
    # Positional paths/env/context stay for an older gateway that calls ensure_model(programs, env, context).
    if runtime.read(runtime.HOME / 'local-editor.json').get('enabled', True) is False:
        raise RuntimeError('Локальная модель остановлена в Supa Dev. Включите её на главном экране.')
    model = runtime.selected_model()
    if model['sha256'] is None:
        raise RuntimeError(f'Контрольная сумма модели «{model["title"]}» ещё не закреплена в этой сборке: ждём доступа '
                           'к закрытому репозиторию Hugging Face. Выберите другую локальную модель в настройках.')
    path = runtime.model_path(model)
    if not path.is_file() or path.stat().st_size != model['sizeBytes']:
        raise RuntimeError('Локальная модель ещё не скачана. Завершите установку окружения в Supa Dev.')
    ensure_server()
    if model.get('minLlamaCppBuild'):
        update_engine(model)
    if context is None:
        context = model['editorContextLength'] if role == 'editor' else runtime.settings().get('local_context', 65536)
    node, _ = runtime.qwen_programs()
    result = runtime.run([node, ROOT / 'components/lmstudio-client/load-model.bundle.mjs',
                          '--role', role, '--context', str(context), '--model', model['id']], timeout=600)
    if result.returncode:
        # The loader ends with one human-readable line.
        lines = [line.strip() for line in result.stderr.splitlines() if line.strip()]
        raise RuntimeError('Не удалось загрузить локальную модель: ' + (lines[-1] if lines else 'см. журнал загрузки модели.'))

def release_model():
    # Status is read-only. Do not use a CLI command that starts a stopped daemon implicitly.
    try:
        lms = runtime.lm_program()
    except RuntimeError:
        return
    result = runtime.run([lms, 'daemon', 'status', '--json'], timeout=10)
    try:
        daemon = json.loads(result.stdout)
    except ValueError as error:
        raise RuntimeError('LM Studio не ответил на проверку состояния; выгрузка не подтверждена.') from error
    if daemon.get('status') == 'not-running':
        return
    if result.returncode or daemon.get('status') != 'running':
        raise RuntimeError('Не удалось проверить состояние LM Studio; выгрузка не подтверждена.')
    node, _ = runtime.qwen_programs()
    try:
        result = runtime.run([node, ROOT / 'components/lmstudio-client/load-model.bundle.mjs', '--unload'], timeout=15)
    except subprocess.TimeoutExpired as error:
        raise RuntimeError('LM Studio не завершил выгрузку за 15 секунд. Редактор не будет загружаться повторно, если остановлен кнопкой. Сохраните диагностику процессов.') from error
    if result.returncode:
        raise RuntimeError('Выгрузка редактора не подтверждена: ' + result.stderr[-500:])

def qwen_command(paths, env, project, args):
    return [paths[2], '--expose-gc', paths[3], *args]

def project_path(value=None, mode='gateway'):
    result = Path(value).expanduser().resolve() if value else Path.cwd()
    if not result.is_dir():
        raise RuntimeError('Рабочая папка не существует.')
    return result

def main():
    parser = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    parser.add_argument('--project')
    parser.add_argument('--gateway-only', action='store_true')
    parser.add_argument('--setup-only', action='store_true')
    parser.add_argument('--status', action='store_true')
    options, args = parser.parse_known_args()
    if options.setup_only:
        ensure_model()
        return 0
    if options.status:
        print(json.dumps(gateway_request('/health'), indent=2))
        return 0
    mode, cloud = runtime.mode(), runtime.provider()
    if mode != 'local':
        runtime.provider_key(cloud)
    key = ensure_gateway()
    if options.gateway_only:
        print(GATEWAY_URL)
        return 0
    project = project_path(options.project)
    local = None
    if mode == 'local':
        model, context = runtime.selected_model(), runtime.settings().get('local_context', 65536)
        local = {'model': model['id'], 'title': model['title'], 'context': context, 'sampling': model['sampling']}
        print(f'Supa Dev: загрузка локальной модели {model["title"]} (контекст {context})…', flush=True)
        # Load before registering: the gateway releases the model of a local session silent for 60 s.
        ensure_model(context=context, role='task')
    try:
        session = gateway_request('/admin/sessions', key, {'project': str(project), 'mode': mode, 'provider': cloud, 'local': local})
    except urllib.error.HTTPError as error:
        raise RuntimeError(json.load(error).get('error', {}).get('message', str(error))) from error
    if session.get('mode') != mode:
        # A gateway that predates modes keeps running while another terminal streams.
        raise RuntimeError('Шлюз ещё не обновился: завершите активный запрос в другом терминале и повторите запуск.')
    try:
        env = environment()
        env['OPENAI_API_KEY'] = session['token']
        if runtime.settings().get('yolo', True) and not any(arg == '--yolo' or arg.startswith('--approval-mode') for arg in args):
            args.insert(0, '--approval-mode=yolo')
        node, cli = runtime.qwen_programs()
        where = f'локальная модель {local["title"]}' if local else f'{cloud["title"]}, модель {session["model"]}'
        note = {'gateway': 'локальная модель редактирует только отклонённые промпты',
                'cloud': 'напрямую, без локальной правки промптов', 'local': 'задачи выполняются на этом компьютере'}[mode]
        print(f'Supa Dev: {where}; {note}.', flush=True)
        process = subprocess.Popen([node, '--expose-gc', cli, *args], cwd=project, env=env)
        repairs = 0
        while process.poll() is None:
            try:
                # Also the heartbeat that keeps a local session's model loaded.
                status = gateway_request('/session', session['token'], timeout=2)
                if status['promptRepairCount'] > repairs:
                    print('\nHTTP 400: локальная правка контекста, затем повтор в облако.', file=sys.stderr, flush=True)
                    repairs = status['promptRepairCount']
            except (OSError, urllib.error.URLError):
                pass
            try:
                process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                pass
        return process.returncode
    finally:
        try:
            gateway_request('/session/end', session['token'], {}, timeout=5)
        except (OSError, ValueError):
            pass

if __name__ == '__main__':
    try:
        sys.exit(main())
    except (RuntimeError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        print('qwen-work: ' + str(error), file=sys.stderr)
        sys.exit(1)
