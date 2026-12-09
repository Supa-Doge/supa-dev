"""Portable installer regressions. Temporary directories and loopback HTTP only."""
import copy
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import io
import json
import os
import subprocess
from pathlib import Path
import tempfile
import threading
import time
import unittest
from unittest.mock import patch, Mock
import urllib.request
import runtime

def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).parent / filename)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value

launcher = module('launcher_test', 'qwen-work.py')
manager = module('manager_test', 'manage.py')
downloader = module('downloader_test', 'download-model.py')
REGISTRY = runtime.local_models()
KEYS = {'qwen': 'SYNTHETIC-QWEN-KEY-41f0', 'kitani': 'SYNTHETIC-KITANI-KEY-9c2e', 'hf': 'hf_SYNTHETIC_TOKEN_77ab'}

class RuntimeTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='supa-runtime-')
        self.addCleanup(self.temp.cleanup)
        self.home = Path(self.temp.name)
        self.backend = self.home / 'runtime/backend'
        self.backend.mkdir(parents=True)
        for target, key, value in [(runtime,'HOME',self.home), (runtime,'ROOT',self.backend), (launcher,'ROOT',self.backend)]:
            patcher = patch.object(target,key,value)
            patcher.start()
            self.addCleanup(patcher.stop)
        user = patch.object(Path,'home',return_value=self.home / 'user')
        user.start()
        self.addCleanup(user.stop)
        runtime.save(self.home / 'config.json', {'workspace':str(self.home/'work'), 'cloud_model':'cloud-a', 'gateway_port':45678})
        gateway = copy.deepcopy(launcher.GATEWAY)
        gateway.update(cloudModels=['cloud-a','cloud-b'],cloudModel='cloud-a',port=45678)
        gateway['providers']['qwencloud'].update(models=['cloud-a','cloud-b'],defaultModel='cloud-a')
        runtime.save(self.backend/'config/gateway.json',gateway)
        runtime.save(self.backend/'config/local-models.json',REGISTRY)
        replace = patch.object(launcher,'GATEWAY',gateway)
        replace.start()
        self.addCleanup(replace.stop)

    def settings(self, **values):
        runtime.save(self.home/'config.json', {**runtime.settings(), **values})

    def synthetic_model(self, **fields):
        model = {**REGISTRY['models'][-1], 'id':'synthetic', 'title':'Synthetic', 'repository':'test/model',
                 'filename':'synthetic.gguf', 'sizeBytes':4, 'sha256':'ab'*32, **fields}
        runtime.save(self.backend/'config/local-models.json', {**REGISTRY, 'default':'synthetic', 'models':[model]})
        home = patch.object(runtime,'lm_home',return_value=self.home/'lm')  # never the real LM Studio folder
        home.start()
        self.addCleanup(home.stop)
        path = runtime.model_path()
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b'gguf')
        return model

    def test_native_model_and_tool_preferences_survive_repeated_configuration(self):
        path = self.home/'qwen-profile/settings.json'
        runtime.save(path, {'tools':{'allowed':['*']},'mcpServers':{'example':{'command':'node'}},'model':{'name':'original'}})
        launcher.configure()
        configured=runtime.read(path)
        self.assertEqual(configured['model']['name'],'cloud-a')
        configured['model']['name']='cloud-b'  # native /model persists its own choice
        runtime.save(path,configured)
        launcher.configure()
        after=runtime.read(path)
        self.assertEqual(after['model']['name'],'cloud-b')
        self.assertEqual(after['tools'],{'allowed':['*']})
        self.assertEqual(after['mcpServers'],configured['mcpServers'])
        self.settings(cloud_model='cloud-c')
        launcher.configure()
        self.assertEqual(runtime.read(path)['model']['name'],'cloud-c')

    def test_install_does_not_modify_shell_profiles_or_create_aliases(self):
        # All external operations are stubs; never download or run the real model.
        user=Path.home()
        user.mkdir()
        profiles=[user/'.bashrc', user/'profile.ps1']
        for path in profiles: path.write_text('user profile',encoding='utf-8')
        fake_launcher, fake_downloader=Mock(), Mock()
        with patch.object(runtime,'qwen_key',return_value='synthetic'), patch.object(manager,'installed',return_value=True), patch.object(manager,'module',side_effect=[fake_launcher,fake_downloader]), patch.object(manager,'status'), patch.object(manager,'emit'), patch.object(runtime,'run',side_effect=AssertionError('Unexpected shell command')):
            manager.install()
        fake_launcher.ensure_gateway.assert_called_once()
        fake_launcher.ensure_server.assert_not_called()
        fake_launcher.ensure_model.assert_not_called()
        fake_downloader.download.assert_called_once()
        for path in profiles: self.assertEqual(path.read_text('utf-8'),'user profile')
        self.assertFalse((user/'.local/bin/qwen-work').exists())
        self.assertFalse((runtime.HOME/'alias-installed.json').exists())

    def test_stopping_editor_persists_pause_even_when_unload_fails(self):
        fake_launcher = Mock()
        fake_launcher.release_model.side_effect = RuntimeError('unload timeout')
        with patch.object(manager, 'module', return_value=fake_launcher), patch.object(manager, 'status'), patch.object(manager, 'emit'):
            with self.assertRaisesRegex(RuntimeError, 'unload timeout'):
                manager.stop_local()
            self.assertFalse(runtime.editor_enabled())
            manager.resume_local()
            self.assertTrue(runtime.editor_enabled())
            fake_launcher.ensure_model.assert_not_called()
            fake_launcher.ensure_server.assert_not_called()

    def test_paused_editor_cannot_restart_runtime(self):
        runtime.save(runtime.HOME/'local-editor.json', {'enabled': False})
        with patch.object(launcher, 'ensure_server', side_effect=AssertionError('must not start')):
            with self.assertRaisesRegex(RuntimeError, 'остановлен'):
                launcher.ensure_model()

    def test_release_never_starts_stopped_daemon_and_targets_only_editor(self):
        status = Mock(returncode=0, stdout='{"status":"not-running"}', stderr='')
        with patch.object(runtime, 'lm_program', return_value='lms'), patch.object(runtime, 'qwen_programs', return_value=('node','cli')), patch.object(runtime, 'run', return_value=status) as run:
            launcher.release_model()
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0], ['lms','daemon','status','--json'])
            run.reset_mock()
            status.stdout = '{"status":"running"}'
            launcher.release_model()
            self.assertEqual(run.call_count, 2)
            self.assertEqual(run.call_args.args[0][-1], '--unload')
            self.assertEqual(run.call_args.kwargs['timeout'], 15)
            run.side_effect = [status, subprocess.TimeoutExpired('synthetic unload', 15)]
            with self.assertRaisesRegex(RuntimeError, 'не завершил выгрузку'):
                launcher.release_model()

    def test_unresponsive_status_does_not_report_success_or_start_daemon(self):
        result = Mock(returncode=1, stdout='not json', stderr='failed')
        with patch.object(runtime, 'lm_program', return_value='lms'), patch.object(runtime, 'run', return_value=result) as run:
            with self.assertRaisesRegex(RuntimeError, 'не подтверждена'):
                launcher.release_model()
            self.assertEqual(run.call_count, 1)

    def test_public_installer_accepts_product_user_agent_and_preserves_error_details(self):
        script=b'#!/bin/sh\nexit 0\n'
        def endpoint(request,timeout):
            # LM Studio rejects the default Python urllib User-Agent with HTTP 403.
            if not request.get_header('User-agent','').startswith('SupaDev/'):
                raise RuntimeError('HTTP 403: default Python user agent')
            return io.BytesIO(script)
        result=Mock(returncode=0,stdout='ready',stderr='')
        with patch.object(urllib.request,'urlopen',side_effect=endpoint),patch.object(runtime,'run',return_value=result):
            manager.vendor_install('https://example.invalid/install.sh','installer.sh')
            self.assertEqual((runtime.HOME/'downloads/installers/installer.sh').read_bytes(),script)
            result.returncode=1
            result.stderr='Missing required dependency: libatomic'
            with self.assertRaisesRegex(RuntimeError,'Missing required dependency: libatomic'):
                manager.vendor_install('https://example.invalid/install.sh','installer.sh')

    def test_non_default_lmstudio_home_and_download_folder(self):
        user=Path.home()
        user.mkdir()
        custom=self.home/'custom lm'
        (user/'.lmstudio-home-pointer').write_text(str(custom),encoding='utf-8')
        runtime.save(custom/'settings.json',{'downloadsFolder':str(self.home/'GGUF models')})
        self.assertEqual(runtime.model_directory(),self.home/'GGUF models')

    def test_sessions_come_from_qwen_listing_newest_first(self):
        project = self.home / 'project'
        project.mkdir()
        lines = [
            json.dumps({'sessionId': '11111111-aaaa', 'mtime': 1000, 'prompt': 'old task\nsecond line', 'cwd': str(project)}),
            'not json',
            json.dumps({'sessionId': 'bad id; calc', 'mtime': 3000, 'prompt': 'injected'}),
            json.dumps({'sessionId': '22222222-bbbb', 'mtime': 2000, 'prompt': 'ignored', 'customTitle': 'Named'}),
        ]
        result = Mock(returncode=0, stdout='\n'.join(lines), stderr='')
        with patch.object(runtime, 'qwen_programs', return_value=('node', 'cli')), patch.object(runtime, 'run', return_value=result) as run, patch.object(manager, 'emit') as emit:
            found = manager.sessions(str(project))
        self.assertEqual(run.call_args.args[0], ['node', 'cli', 'sessions', 'list', '--json', '--limit', '100'])
        self.assertEqual(run.call_args.kwargs['cwd'], project.resolve())
        self.assertEqual([(item['id'], item['title']) for item in found], [('22222222-bbbb', 'Named'), ('11111111-aaaa', 'old task')])
        emit.assert_called_once_with('sessions', items=found)
        result.returncode, result.stdout, result.stderr = 1, '', 'boom'
        with patch.object(runtime, 'qwen_programs', return_value=('node', 'cli')), patch.object(runtime, 'run', return_value=result):
            with self.assertRaisesRegex(RuntimeError, 'boom'):
                manager.sessions(str(project))

    def test_sessions_from_other_qwen_homes_are_imported_without_overwriting(self):
        plain = Path.home() / '.qwen/projects/c--work/chats/plain-session-1.jsonl'
        old = runtime.workspace() / '.qwen/gateway/runtime/projects/c--work/chats/cloud-session-1.jsonl'
        for path, text in ((plain, '{"a":1}\n{"partial'), (old, '{"b":1}\n')):
            path.parent.mkdir(parents=True)
            path.write_text(text, encoding='utf-8')
        old.with_name('cloud-session-1.title.json').write_text('{"displayName":"t"}', encoding='utf-8')
        chats = runtime.HOME / 'qwen-profile/runtime/projects/c--work/chats'
        self.assertEqual(manager.import_sessions(), 2)
        self.assertEqual((chats / plain.name).read_text('utf-8'), '{"a":1}\n')  # unfinished line dropped
        self.assertTrue((chats / 'cloud-session-1.title.json').is_file())
        self.assertEqual(manager.import_sessions(), 0)
        with plain.open('a', encoding='utf-8') as stream:
            stream.write('":2}\n')  # the original keeps growing: refreshed
        with (chats / old.name).open('a', encoding='utf-8') as stream:
            stream.write('{"continued":"in Supa Dev"}\n')
        with old.open('a', encoding='utf-8') as stream:
            stream.write('{"b":2}\n{"b":3}\n{"b":4}\n')  # continued in both places: Supa Dev's copy wins
        self.assertEqual(manager.import_sessions(), 1)
        self.assertEqual((chats / plain.name).read_text('utf-8'), '{"a":1}\n{"partial":2}\n')
        self.assertIn('in Supa Dev', (chats / old.name).read_text('utf-8'))
        self.assertEqual(old.read_text('utf-8').count('\n'), 4)  # original untouched

    def test_launch_resumes_only_plain_session_ids(self):
        project = self.home / 'project'
        project.mkdir()
        fake = Mock()
        with patch.object(runtime, 'qwen_programs'), patch.object(runtime, 'mode', return_value='local'), patch.object(manager, 'module', return_value=fake), patch.object(runtime, 'environment', return_value={}), patch.object(manager.shutil, 'which', side_effect=lambda name: '/usr/bin/xterm' if name == 'xterm' else None), patch.object(manager.subprocess, 'Popen') as popen, patch.object(manager, 'emit'):
            manager.launch(str(project), '9f50f08d-8c76-4b0e-8766-b6caa5e71ca4')
            self.assertIn('--resume=9f50f08d-8c76-4b0e-8766-b6caa5e71ca4', ' '.join(popen.call_args.args[0]))
            for bad in ("x'; Remove-Item", '--help', 'short'):
                with self.assertRaisesRegex(RuntimeError, 'идентификатор'):
                    manager.launch(str(project), bad)
            self.assertEqual(popen.call_count, 1)

    def test_native_arguments_are_forwarded(self):
        args=['--resume','some-session','--model','custom-cloud','--approval-mode=default','--include-directories','../other']
        self.assertEqual(launcher.qwen_command(('', '', 'node','cli'),{},self.home,args),['node','--expose-gc','cli',*args])

    def test_configure_writes_each_mode_without_real_keys(self):
        path, base = self.home/'qwen-profile/settings.json', launcher.GATEWAY_URL + '/v1'
        own = {'id':'own-server', 'baseUrl':'https://example.invalid/v1'}
        runtime.save(path, {'modelProviders':{'openai':[own]}})
        def configure(**values):
            self.settings(**values)
            launcher.configure()
            profile = runtime.read(path)
            self.assertEqual(profile['modelProviders']['openai'][0], own)  # other servers' entries stay
            return profile['modelProviders']['openai'][1:], profile['model']
        with patch.object(runtime,'secrets',return_value=KEYS):
            entries, model = configure()
            self.assertEqual([(e['id'], e['baseUrl'], e['envKey']) for e in entries], [('cloud-a', base, 'OPENAI_API_KEY'), ('cloud-b', base, 'OPENAI_API_KEY')])
            self.assertEqual(model, {'name':'cloud-a', 'baseUrl':base})
            entries, model = configure(mode='cloud', provider='kitani')
            self.assertEqual([(e['id'], e['generationConfig']['contextWindowSize']) for e in entries], [('qwen/qwen4-35b-a3b-uncensored', 1000000)])
            self.assertEqual(model['name'], 'qwen/qwen4-35b-a3b-uncensored')
            entries, model = configure(mode='local', local_context=131072)
            self.assertEqual([(e['id'], e['name'], e['baseUrl'], e['generationConfig']['contextWindowSize']) for e in entries],
                             [('local-coder', runtime.selected_model()['title'], base, 131072)])
            self.assertEqual(model['name'], 'local-coder')
            entries, model = configure(mode='gateway', provider='qwencloud')
            self.assertEqual((len(entries), model['name']), (2, 'cloud-a'))
        for written in (path, self.home/'config.json', self.home/'qwen-selection.json', self.backend/'config/gateway.runtime.json'):
            text = written.read_text('utf-8')
            for key in KEYS.values():
                self.assertNotIn(key, text)

    def test_cloud_mode_install_does_not_touch_lm_studio_or_model(self):
        self.settings(mode='cloud')
        fake_launcher = Mock()
        with patch.object(runtime,'provider_key',return_value='synthetic'), patch.object(runtime,'qwen_programs',return_value=('node','cli')), \
                patch.object(runtime,'lm_program',side_effect=AssertionError('LM Studio is not needed')), \
                patch.object(manager,'vendor_install',side_effect=AssertionError('nothing to install')), \
                patch.object(manager,'module',side_effect=[fake_launcher]), patch.object(manager,'status'), patch.object(manager,'emit'):
            manager.install()
        fake_launcher.configure.assert_called_once()
        fake_launcher.ensure_gateway.assert_called_once()

    def test_gated_model_without_hf_token_fails_before_installing(self):
        self.settings(local_model='qwen4-35b-a3b-mix33')
        with patch.dict(os.environ,{'HF_TOKEN':''}), patch.object(runtime,'qwen_key',return_value='synthetic'), \
                patch.object(runtime,'qwen_programs',side_effect=AssertionError('must fail first')), \
                patch.object(manager,'module',side_effect=AssertionError('must fail first')), patch.object(manager,'emit'):
            with self.assertRaisesRegex(RuntimeError,'HF-токен'):
                manager.install()

    def test_model_without_pinned_checksum_is_refused(self):
        self.settings(local_model='qwen4-35b-a3b-mix33')
        with patch.object(launcher,'ensure_server',side_effect=AssertionError('must not start')):
            with self.assertRaisesRegex(RuntimeError,'Контрольная сумма'):
                launcher.ensure_model(context=65536, role='task')

    def test_loader_arguments_weekly_engine_update_and_readable_errors(self):
        self.synthetic_model(minLlamaCppBuild=12969)
        calls, loader_error = [], ''
        def run(args, timeout=300, **_):
            calls.append([str(arg) for arg in args])
            update = args[1:3] == ['runtime','update']
            return Mock(returncode=int(update or bool(loader_error)), stdout='', stderr='offline' if update else loader_error)
        with patch.object(launcher,'ensure_server'), patch.object(runtime,'lm_program',return_value='lms'), \
                patch.object(runtime,'qwen_programs',return_value=('node','cli')), patch.object(runtime,'run',side_effect=run), \
                patch('sys.stderr',new_callable=io.StringIO) as stderr:
            launcher.ensure_model(context=65536, role='task')
            launcher.ensure_model(('lms','','node','cli'), {}, 16384)  # an older gateway's positional call
            runtime.save(runtime.HOME/'llama-cpp-update.json', {'synthetic': time.time() - 8 * 86400})
            launcher.ensure_model()
            loader_error = 'trace line\nНе хватает видеопамяти для модели.\n'
            with self.assertRaisesRegex(RuntimeError,'^Не удалось загрузить локальную модель: Не хватает видеопамяти для модели.$'):
                launcher.ensure_model()
        self.assertEqual([call for call in calls if call[1:3] == ['runtime','update']], [['lms','runtime','update','llama.cpp','-y']] * 2)
        loads = [call[2:] for call in calls if call[0] == 'node']
        self.assertEqual(loads[:3], [['--role','task','--context','65536','--model','synthetic'],
                                     ['--role','editor','--context','16384','--model','synthetic'],
                                     ['--role','editor','--context','16384','--model','synthetic']])
        self.assertIn('offline', stderr.getvalue())

    def test_status_reports_model_state_without_starting_lm_studio(self):
        self.synthetic_model()
        daemon, commands = 'not-running', []
        def run(args, timeout=300, **_):
            commands.append(args[1])
            return Mock(stdout=json.dumps({'status':daemon} if args[1] == 'daemon' else [{'identifier':'local-coder'}]))
        runtime.save(self.backend/'output/model-load.json', {'modelId':'synthetic', 'cpuExpertLayers':20, 'expertLayers':40})
        with patch.object(runtime,'lm_program',return_value='lms'), patch.object(runtime,'run',side_effect=run), \
                patch.object(manager,'module',side_effect=OSError('no gateway')), patch.object(manager,'emit'):
            model = manager.status()['model']
            self.assertEqual((model['state'], model['needed'], model['cpuExpertLayers'], model['expertLayers']), ('downloaded', True, 20, 40))
            self.assertEqual(commands, ['daemon'])  # never `lms ps`, which could start the daemon
            daemon = 'running'
            self.settings(mode='cloud')
            result = manager.status()
            self.assertEqual((result['model']['state'], result['model']['needed'], result['mode']), ('loaded', False, {'value':'cloud'}))
            self.synthetic_model(sha256=None)
            self.assertEqual(manager.status()['model']['state'], 'unavailable')

    def test_resumable_model_download_hash_and_existing_file_reuse(self):
        body=b'synthetic gguf bytes\x00' * 256
        digest=self.download_registry(body)['sha256']
        pieces=self.home/'downloads'/digest
        pieces.mkdir(parents=True)
        (pieces/'00000.part').write_bytes(body[:13])
        requests=[]
        self.use_hub(self.serve(self.range_handler(body,requests)))
        target=downloader.download()
        self.assertEqual(target.read_bytes(),body)
        self.assertEqual(requests,[(13,len(body)-1,None)])
        self.assertFalse(list(pieces.glob('*.part')))
        downloader.download()
        self.assertEqual(len(requests),1)
        target.write_bytes(b'x'*len(body))
        # Coarse Linux mtime can repeat within one tick; a real later edit moves it.
        os.utime(target, ns=(target.stat().st_atime_ns, target.stat().st_mtime_ns + 10**9))
        with self.assertRaisesRegex(RuntimeError,'контрольная сумма'): downloader.download()
        self.assertEqual(target.read_bytes(),b'x'*len(body))

    def download_registry(self, body, **fields):
        model={'id':'synthetic','title':'Synthetic','repository':'test/model','revision':'fixed','filename':'synthetic.gguf',
               'sizeBytes':len(body),'sha256':hashlib.sha256(body).hexdigest(),'gated':False,**fields}
        runtime.save(self.backend/'config/local-models.json',{'default':'synthetic','identifier':'local-coder','models':[model]})
        return model

    def serve(self, handler):
        server=ThreadingHTTPServer(('127.0.0.1',0),handler)
        threading.Thread(target=server.serve_forever,daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f'http://127.0.0.1:{server.server_port}'

    def use_hub(self, url, token=''):
        # Loopback stands in for huggingface.co; system proxies are bypassed.
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),downloader.SameOriginAuth)
        for target,key,value in [(downloader,'HF',url),(downloader,'opener',opener),(runtime,'hf_token',Mock(return_value=token))]:
            patcher=patch.object(target,key,value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def range_handler(self, body, requests):
        class Handler(BaseHTTPRequestHandler):
            def log_message(self,*args): pass
            def do_GET(self):
                start,end=map(int,self.headers['Range'].removeprefix('bytes=').split('-'))
                requests.append((start,end,self.headers['Authorization']))
                self.send_response(206)
                self.send_header('Content-Range',f'bytes {start}-{end}/{len(body)}')
                self.end_headers()
                self.wfile.write(body[start:end+1])
        return Handler

    def test_model_download_access_errors_are_clear_and_not_retried(self):
        self.download_registry(b'gated'*100,gated=True)
        for code,message in [(401,'Нужен токен Hugging Face для модели Synthetic'),(403,'примите условия на странице https://huggingface.co/test/model')]:
            requests=[]
            class Handler(BaseHTTPRequestHandler):
                def log_message(self,*args): pass
                def do_GET(self):
                    requests.append(self.headers['Authorization'])
                    self.send_response(code)
                    self.end_headers()
            self.use_hub(self.serve(Handler),token='secret')
            with self.assertRaisesRegex(RuntimeError,message): downloader.download()
            self.assertEqual(requests,['Bearer secret'])

    def test_model_download_token_is_dropped_after_cross_host_redirect(self):
        body=b'cdn bytes'*100
        self.download_registry(body,gated=True)
        hub,cdn_requests=[],[]
        cdn=self.serve(self.range_handler(body,cdn_requests))
        class Redirect(BaseHTTPRequestHandler):
            def log_message(self,*args): pass
            def do_GET(self):
                hub.append(self.headers['Authorization'])
                self.send_response(302)
                self.send_header('Location',cdn+'/signed')
                self.end_headers()
        self.use_hub(self.serve(Redirect),token='secret')
        self.assertEqual(downloader.download().read_bytes(),body)
        self.assertEqual(hub,['Bearer secret'])
        self.assertEqual(cdn_requests,[(0,len(body)-1,None)])

    def test_model_without_pinned_checksum_is_refused(self):
        self.download_registry(b'unpinned',sha256=None)
        with self.assertRaisesRegex(RuntimeError,'не закреплена'): downloader.download()
        self.assertFalse((self.home/'downloads').exists())

    def test_model_download_assembles_in_place_and_resumes_staged_file(self):
        body=bytes(range(256))*21  # five 1 KiB chunks and a short last one
        digest=self.download_registry(body)['sha256']
        pieces=self.home/'downloads'/digest
        requests=[]
        self.use_hub(self.serve(self.range_handler(body,requests)))
        chunk=patch.object(downloader,'CHUNK',1024)
        chunk.start()
        self.addCleanup(chunk.stop)
        disk=Mock(free=len(body)+1023)
        with patch.object(downloader.shutil,'disk_usage',return_value=disk):
            with self.assertRaisesRegex(RuntimeError,'Недостаточно места'): downloader.download()
            disk.free+=1  # final size plus one chunk, never a second full copy
            target=downloader.download()
        self.assertEqual(target.read_bytes(),body)
        self.assertEqual(len(requests),6)
        self.assertFalse(list(pieces.glob('*.part')))
        # Interrupted mid-append of chunk 1 (chunk 0 part not yet deleted) while chunk 2 was half downloaded.
        target.unlink()
        target.with_name(target.name+'.download').write_bytes(body[:1536])
        (pieces/'00000.part').write_bytes(body[:1024])
        (pieces/'00002.part').write_bytes(body[2048:2100])
        requests.clear()
        self.assertEqual(downloader.download().read_bytes(),body)
        self.assertEqual(sorted(requests),[(1024,2047,None),(2100,3071,None),(3072,4095,None),(4096,5119,None),(5120,5375,None)])
        self.assertFalse(list(pieces.glob('*.part')))

if __name__=='__main__': unittest.main(verbosity=2)
