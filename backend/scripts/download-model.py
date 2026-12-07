"""Resumable, bounded parallel GGUF download with pinned SHA-256 verification."""
from concurrent.futures import FIRST_EXCEPTION, ThreadPoolExecutor, wait
import hashlib
import os
import shutil
from pathlib import Path
import sys
import threading
import time
import urllib.parse
import urllib.request
sys.path.insert(0, str(Path(__file__).resolve().parent))
import runtime

HF = 'https://huggingface.co'
CHUNK = 64 * 1024 * 1024

class SameOriginAuth(urllib.request.HTTPRedirectHandler):
    # urllib copies Authorization to redirects; Hugging Face redirects downloads to a CDN on another host.
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        new = super().redirect_request(request, fp, code, msg, headers, newurl)
        if new is not None and urllib.parse.urlsplit(newurl)[:2] != urllib.parse.urlsplit(request.full_url)[:2]:
            new.remove_header('Authorization')
        return new

opener = urllib.request.build_opener(SameOriginAuth)

def digest(path, notify=lambda *_: None):
    total = path.stat().st_size
    done, last, value = 0, 0, hashlib.sha256()
    with path.open('rb') as source:
        while block := source.read(4 * 1024 * 1024):
            value.update(block)
            done += len(block)
            if time.monotonic() - last > 0.5:
                notify('Проверка SHA-256 модели', done / max(total, 1))
                last = time.monotonic()
    return value.hexdigest()

def download(notify=lambda *_: None, model=None):
    model = model or runtime.selected_model()
    if not model.get('sha256'):
        raise RuntimeError(f'Контрольная сумма модели «{model["title"]}» ещё не закреплена в этой сборке Supa Dev. Выберите другую модель в настройках.')
    target = runtime.model_path(model)
    stamp_path = runtime.HOME / f'model-verification-{model["id"]}.json'
    def stamp():
        stat = target.stat()
        runtime.save(stamp_path, {'path': str(target), 'size': stat.st_size, 'mtime': stat.st_mtime_ns, 'sha256': model['sha256']})
    if target.exists() and target.stat().st_size == model['sizeBytes']:
        stat, previous = target.stat(), runtime.read(stamp_path)
        if previous == {'path': str(target), 'size': stat.st_size, 'mtime': stat.st_mtime_ns, 'sha256': model['sha256']}:
            notify('Используется установленная модель', 1)
            return target
        if digest(target, notify) == model['sha256']:
            stamp()
            return target
        raise RuntimeError('У существующего GGUF другая контрольная сумма. Исходный файл сохранён; проверьте модель в LM Studio.')
    target.parent.mkdir(parents=True, exist_ok=True)
    pieces = runtime.HOME / 'downloads' / model['sha256']
    pieces.mkdir(parents=True, exist_ok=True)
    size = model['sizeBytes']
    ranges = [(i, start, min(start + CHUNK, size)-1) for i, start in enumerate(range(0, size, CHUNK))]
    staged = target.with_name(target.name + '.download')
    # Appended parts are deleted, so whole chunks already in the staged file are the resume point.
    length = staged.stat().st_size if staged.exists() else 0
    appended = sum(1 for _, _, end in ranges if end < length)
    prefix = ranges[appended][1] if appended < len(ranges) else size
    for index, _, _ in ranges[:appended]:
        (pieces / f'{index:05}.part').unlink(missing_ok=True)
    pending = ranges[appended:]
    remaining = max(0, size - prefix - sum(path.stat().st_size for path in pieces.glob('*.part')))
    same_volume = pieces.stat().st_dev == target.parent.stat().st_dev
    # Parts move into the staged file one by one: one extra chunk instead of a second full copy.
    target_required = remaining + CHUNK if same_volume else size - prefix
    if shutil.disk_usage(target.parent).free < target_required or (not same_volume and shutil.disk_usage(pieces).free < remaining):
        raise RuntimeError(f'Недостаточно места для модели. Нужно до {target_required / 1e9:.1f} GB свободного места с учётом временных частей.')
    url = f'{HF}/{model["repository"]}/resolve/{model["revision"]}/{model["filename"]}'
    # A stale token is rejected even for public repositories, so send it only where it is needed.
    token = runtime.hf_token() if model.get('gated') else ''
    auth = {'Authorization': f'Bearer {token}'} if token else {}
    denied = {401: f'Нужен токен Hugging Face для модели {model["title"]}. Введите его в настройках Supa Dev.',
              403: f'Нет доступа к модели {model["title"]}: примите условия на странице https://huggingface.co/{model["repository"]} и проверьте токен.'}
    complete, guard = prefix, threading.Lock()
    def fetch(item):
        nonlocal complete
        index, start, end = item
        path = pieces / f'{index:05}.part'
        expected = end - start + 1
        downloaded = path.stat().st_size if path.exists() else 0
        if downloaded > expected:
            path.write_bytes(b'')
            downloaded = 0
        with guard:
            complete += downloaded
        for attempt in range(4):
            try:
                if downloaded < expected:
                    request = urllib.request.Request(url, headers={'Range': f'bytes={start + downloaded}-{end}', 'User-Agent':'SupaDev/0.1', **auth})
                    with opener.open(request, timeout=60) as response:
                        if response.status != 206 or not response.headers.get('Content-Range','').startswith(f'bytes {start+downloaded}-{end}/'):
                            raise RuntimeError('Сервер не подтвердил диапазон загрузки.')
                        with path.open('ab') as out:
                            while block := response.read(min(1024 * 1024, expected-downloaded)):
                                out.write(block)
                                downloaded += len(block)
                                with guard:
                                    complete += len(block)
                                if downloaded == expected:
                                    break
                if downloaded != expected:
                    raise RuntimeError('Неполная часть модели.')
                return path
            except Exception as error:
                if isinstance(error, urllib.error.HTTPError) and error.code in denied:
                    raise RuntimeError(denied[error.code]) from None
                if attempt == 3:
                    raise
                time.sleep(1 + attempt)
    pool = ThreadPoolExecutor(max_workers=model.get('downloadWorkers', 8))
    try:
        futures = [pool.submit(fetch, item) for item in pending]
        while True:
            finished, running = wait(futures, timeout=0.5, return_when=FIRST_EXCEPTION)
            for future in finished:
                future.result()  # the first failure stops the whole download
            if not running:
                break
            notify(f'Загрузка модели: {complete / 1e9:.1f} / {size / 1e9:.1f} GB', complete / size)
    finally:
        pool.shutdown(cancel_futures=True)
    value = hashlib.sha256()
    with staged.open('a+b') as out:
        out.truncate(prefix)
        out.seek(0)
        # shortcut: resuming re-reads the staged prefix to hash it (up to the whole file); store hash state if resumes get frequent.
        while block := out.read(CHUNK):
            value.update(block)
            notify('Проверка уже собранной части модели', out.tell() / size)
        for index, _, _ in pending:
            part = pieces / f'{index:05}.part'
            block = part.read_bytes()
            out.write(block)
            value.update(block)
            out.flush()
            part.unlink()
            notify('Сборка и проверка модели', out.tell() / size)
    if value.hexdigest() != model['sha256']:
        for path in pieces.glob('*.part'):
            assert path.resolve().is_relative_to((runtime.HOME / 'downloads').resolve())
            path.unlink()
        staged.unlink()
        raise RuntimeError('SHA-256 загруженной модели не совпал. Повреждённые временные части удалены; повторите загрузку.')
    os.replace(staged, target)
    stamp()
    notify('Модель скачана и проверена', 1)
    return target
