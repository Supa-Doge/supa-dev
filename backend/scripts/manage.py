"""Installer/status/terminal bridge. JSON-lines is the desktop application's IPC."""
import argparse
from datetime import datetime
import importlib.util
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import urllib.request
sys.path.insert(0, str(Path(__file__).resolve().parent))
import runtime

def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded

def emit(kind, **value):
    print(json.dumps({'type': kind, **value}, ensure_ascii=False), flush=True)

def progress(message, value=0):
    emit('progress', message=message, progress=value)

def installed(check):
    try:
        return check()
    except (OSError, RuntimeError):
        return None

def model_loaded(lms, identifier):
    # Read-only: never use a CLI command that starts a stopped daemon implicitly.
    try:
        if json.loads(runtime.run([lms, 'daemon', 'status', '--json'], timeout=10).stdout).get('status') != 'running':
            return False
        loaded = json.loads(runtime.run([lms, 'ps', '--json'], timeout=10).stdout)
    except (OSError, ValueError, AttributeError, subprocess.TimeoutExpired):
        return False
    return isinstance(loaded, list) and any(isinstance(item, dict) and item.get('identifier') == identifier for item in loaded)

def status():
    qwen = installed(runtime.qwen_programs)
    lm = installed(runtime.lm_program)
    mode = runtime.mode()
    try:
        model = runtime.selected_model()
    except RuntimeError as error:  # a stale model id must not hide the other components
        model = {**runtime.local_models()['models'][0], 'id': '', 'title': str(error), 'sha256': None, 'identifier': ''}
    path = runtime.model_path(model)
    ready = bool(model['id']) and path.is_file() and path.stat().st_size == model['sizeBytes']
    state = ('unavailable' if model['sha256'] is None else 'missing' if not ready
             else 'loaded' if lm and model_loaded(lm, model['identifier']) else 'downloaded')
    entry = {'ready': ready, 'detail': str(path), 'state': state, 'id': model['id'], 'title': model['title'],
             'sizeBytes': model['sizeBytes'], 'needed': mode != 'cloud'}
    try:
        load = runtime.read(runtime.ROOT / 'output/model-load.json')
    except ValueError:  # the loader may be rewriting it right now
        load = {}
    if load.get('modelId') == model['id']:
        entry.update(cpuExpertLayers=load.get('cpuExpertLayers'), expertLayers=load.get('expertLayers'))
    result = {
        'python': {'ready': True, 'detail': sys.version.split()[0]},
        'qwen': {'ready': bool(qwen), 'detail': str(Path(qwen[1]).parent) if qwen else 'Нужна установка'},
        'lmstudio': {'ready': bool(lm), 'detail': lm or 'Официальный runtime LM Studio / llmster'},
        'model': entry,
        'gateway': {'ready': False, 'detail': f'127.0.0.1:{runtime.gateway_config()["port"]}'},
        'local_editor': {'enabled': runtime.editor_enabled()},
        'mode': {'value': mode},
    }
    try:
        launcher = module('qwen_launcher', runtime.ROOT / 'scripts/qwen-work.py')
        health = launcher.gateway_request('/health', timeout=2)
        result['gateway']['ready'] = health.get('runtimeRoot') == str(runtime.ROOT)
    except (OSError, ValueError):
        pass
    emit('status', components=result)
    return result

def vendor_install(url, filename, arguments=()):
    directory = runtime.HOME / 'downloads/installers'
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / filename
    request = urllib.request.Request(url, headers={'User-Agent': 'SupaDev/1'})
    with urllib.request.urlopen(request, timeout=60) as response:
        script = response.read(4 * 1024 * 1024 + 1)
    if len(script) > 4 * 1024 * 1024:
        raise RuntimeError(f'Установщик {filename} превышает допустимый размер.')
    path.write_bytes(script)
    if runtime.WIN:
        command = ['powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(path), *arguments]
    else:
        command = ['bash', str(path), *arguments]
    # The official full llmster runtime can exceed 1 GB; slow links need more than 15 minutes.
    result = runtime.run(command, timeout=3600)
    log = runtime.HOME / 'logs' / (filename + '.log')
    log.parent.mkdir(parents=True, exist_ok=True)
    log.write_text(result.stdout + result.stderr, encoding='utf-8')
    if result.returncode:
        detail = (result.stderr.strip() or result.stdout.strip())[-1200:]
        raise RuntimeError(f'Установщик {filename} завершился с ошибкой:\n{detail}\nЖурнал: {log}')

def install():
    mode = runtime.mode()
    if mode != 'local':
        runtime.provider_key()
    # The cloud mode needs only Qwen Code and the gateway: no LM Studio, no model download.
    model = None if mode == 'cloud' else runtime.selected_model()
    if model and model.get('gated') and not runtime.hf_token():
        raise RuntimeError(f'Модель «{model["title"]}» в закрытом репозитории Hugging Face. Введите HF-токен в настройках '
                           'Supa Dev и примите условия модели на её странице Hugging Face.')
    progress('Проверка Qwen Code')
    if not installed(runtime.qwen_programs):
        progress('Установка Qwen Code с официального сервера')
        suffix = 'ps1' if runtime.WIN else 'sh'
        vendor_install(f'https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.{suffix}',
                       f'install-qwen.{suffix}', () if runtime.WIN else ('--method', 'standalone'))
        runtime.qwen_programs()
    if model:
        progress('Проверка LM Studio')
        if not installed(runtime.lm_program):
            progress('Установка официального LM Studio runtime (llmster)')
            suffix = 'ps1' if runtime.WIN else 'sh'
            vendor_install(f'https://lmstudio.ai/install.{suffix}', f'install-lmstudio.{suffix}')
            runtime.lm_program()
    launcher = module('qwen_launcher', runtime.ROOT / 'scripts/qwen-work.py')
    if model:
        module('model_downloader', runtime.ROOT / 'scripts/download-model.py').download(progress)
    progress('Настройка Qwen Code и шлюза')
    launcher.configure()
    launcher.ensure_gateway()
    status()
    progress('Окружение готово', 1)

def stop_local():
    # Persist the stop before contacting the runtime: an in-flight loader must not reload it.
    runtime.save(runtime.HOME / 'local-editor.json', {'enabled': False})
    status()
    progress('Остановка и выгрузка локальной модели')
    module('qwen_launcher', runtime.ROOT / 'scripts/qwen-work.py').release_model()
    progress('Локальная модель остановлена и выгружена. Облачные режимы продолжают работать.', 1)

def resume_local():
    runtime.save(runtime.HOME / 'local-editor.json', {'enabled': True})
    status()
    progress('Локальная модель включена. Она загрузится, только когда понадобится.', 1)

def legacy_session_roots():
    """Qwen runtime dirs outside Supa Dev's profile: plain `qwen` and the qwen-work launcher Supa Dev replaced."""
    old = runtime.workspace() / '.qwen'
    return [Path.home() / '.qwen', *(old / mode / 'runtime' for mode in ('gateway', 'cloud', 'local'))]

def import_sessions():
    """Copy sessions from other Qwen homes so Supa Dev can list and resume them. Originals stay untouched."""
    target = runtime.HOME / 'qwen-profile/runtime/projects'
    index_path = runtime.HOME / 'imported-sessions.json'
    index, copied = runtime.read(index_path), 0
    for root in legacy_session_roots():
        for chat in root.glob('projects/*/chats/*.jsonl'):
            dest = target / chat.parent.parent.name / 'chats' / chat.name
            source = chat.stat()
            if dest.exists() and (index.get(str(dest)) != dest.stat().st_size or source.st_size <= dest.stat().st_size):
                continue  # continued in Supa Dev (never overwrite) or nothing new in the original
            data = chat.read_bytes()
            data = data[:data.rfind(b'\n') + 1]  # the original may be mid-write in a running Qwen
            if not data or (dest.exists() and len(data) <= dest.stat().st_size):
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            temporary = dest.with_name(dest.name + '.tmp')
            temporary.write_bytes(data)
            os.utime(temporary, ns=(source.st_atime_ns, source.st_mtime_ns))  # the list orders by last activity
            os.replace(temporary, dest)
            title = chat.with_name(chat.stem + '.title.json')
            if title.is_file():
                shutil.copyfile(title, dest.with_name(title.name))
            index[str(dest)] = len(data)
            copied += 1
    if copied:
        runtime.save(index_path, index)
    return copied

def sessions(project, limit=100):
    """Recent Qwen Code sessions of a project folder, newest first, from Qwen's own listing."""
    folder = Path(project).expanduser().resolve() if project else runtime.workspace()
    if not folder.is_dir():
        emit('sessions', items=[])
        return []
    import_sessions()
    node, cli = runtime.qwen_programs()
    result = runtime.run([node, cli, 'sessions', 'list', '--json', '--limit', str(limit)], timeout=60, cwd=folder)
    if result.returncode:
        detail = (result.stderr.strip() or result.stdout.strip()).splitlines()
        raise RuntimeError('Не удалось получить список сессий Qwen: ' + (detail[-1] if detail else f'код {result.returncode}'))
    found = []
    for line in result.stdout.splitlines():
        try:
            item = json.loads(line)
        except ValueError:
            continue
        if not isinstance(item, dict) or not SESSION_ID.fullmatch(str(item.get('sessionId', ''))):
            continue
        text = (item.get('customTitle') or item.get('prompt') or '').strip()
        mtime = item.get('mtime') or 0
        found.append({'id': item['sessionId'], 'title': text.splitlines()[0][:300] if text else 'Без названия',
                      'when': datetime.fromtimestamp(mtime / 1000).strftime('%d.%m.%Y %H:%M') if mtime else '',
                      'cwd': item.get('cwd') or str(folder), 'mtime': mtime})
    found.sort(key=lambda item: item['mtime'], reverse=True)
    emit('sessions', items=found)
    return found

SESSION_ID = re.compile(r'[A-Za-z0-9][A-Za-z0-9_-]{7,63}')

def launch(project, resume=None):
    folder = Path(project).expanduser().resolve() if project else runtime.workspace()
    if not folder.is_dir():
        raise RuntimeError('Выбранная папка проекта не существует.')
    # The id ends up in a PowerShell command line: accept only plain session ids.
    if resume is not None and not SESSION_ID.fullmatch(resume):
        raise RuntimeError('Неверный идентификатор сессии Qwen.')
    extra = [f'--resume={resume}'] if resume else []
    runtime.qwen_programs()
    if runtime.mode() != 'local':
        runtime.provider_key()
    launcher = module('qwen_launcher', runtime.ROOT / 'scripts/qwen-work.py')
    launcher.configure()
    launcher.ensure_gateway()
    env = runtime.environment()
    executable = str(Path(sys.executable).resolve())
    script = str(runtime.ROOT / 'scripts/qwen-work.py')
    if runtime.WIN:
        quote = lambda value: "'" + value.replace("'", "''") + "'"
        expression = ' '.join(['&', quote(executable), quote(script), '--project', quote(str(folder)), *map(quote, extra)])
        # Visible by design: this is the terminal the user explicitly requested.
        command = ['powershell.exe', '-NoExit', '-Command', expression]
        if shutil.which('wt.exe'):
            command = ['wt.exe', '-d', str(folder), *command]
            subprocess.Popen(command, cwd=folder, env=env)
        else:
            subprocess.Popen(command, cwd=folder, env=env, creationflags=subprocess.CREATE_NEW_CONSOLE)
    else:
        args = [executable, script, '--project', str(folder), *extra]
        for terminal, separator in [('x-terminal-emulator','-e'), ('gnome-terminal','--'), ('konsole','-e'), ('xfce4-terminal','-x'), ('xterm','-e')]:
            if shutil.which(terminal):
                subprocess.Popen([terminal, separator, *args], cwd=folder, env=env, start_new_session=True)
                break
        else:
            raise RuntimeError('Не найден терминал. Установите xterm и повторите запуск.')
    emit('log', message='Qwen открыт в терминале' + (f', продолжается сессия {resume}.' if resume else '.'))

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=['status','install','configure','launch','sessions','stop-local','resume-local'])
    parser.add_argument('--project')
    parser.add_argument('--resume')
    args = parser.parse_args()
    if args.action == 'status':
        status()
    elif args.action == 'install':
        install()
    elif args.action == 'launch':
        launch(args.project, args.resume)
    elif args.action == 'sessions':
        sessions(args.project)
    elif args.action == 'stop-local':
        stop_local()
    elif args.action == 'resume-local':
        resume_local()
    else:
        module('qwen_launcher', runtime.ROOT / 'scripts/qwen-work.py').configure()
        status()
    emit('done')

if __name__ == '__main__':
    try:
        main()
    except Exception as error:
        emit('error', message=str(error))
        sys.exit(1)
