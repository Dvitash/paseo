"""Drive actual OMP eval kernels without sending a prompt to a model provider."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from threading import Thread, Timer
import unittest


class LocalProvider(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        delta = {'role': 'assistant'}
        # Registry discovery sends unrelated capability probes first.
        if 'signal fixture' in str(request['messages']) and self.server.calls:
            language, code = self.server.calls.pop(0)
            args = json.dumps(dict(language=language, code=code))
            delta['tool_calls'] = [dict(id=f'call_{language}', index=0, type='function',
                                        function=dict(name='eval', arguments=args))]
            reason = 'tool_calls'
        else:
            delta['content'] = 'done'
            reason = 'stop'
        for content, finish in ((delta, None), ({}, reason)):
            packet = dict(id='fixture', object='chat.completion.chunk', model='guard',
                          choices=[dict(index=0, delta=content, finish_reason=finish)])
            self.wfile.write(('data: ' + json.dumps(packet) + '\n\n').encode())
        self.wfile.write(b'data: [DONE]\n\n')


@unittest.skipUnless(sys.platform == 'linux' and shutil.which('omp'), 'Spark OMP required')
class EvalGuard(unittest.TestCase):
    def test_retained_python_and_js(self):
        launcher = Path(__file__).resolve().parents[1] / 'paseo-omp'
        with tempfile.TemporaryDirectory() as home, ThreadingHTTPServer(('127.0.0.1', 0), LocalProvider) as server:
            Thread(target=server.serve_forever, daemon=True).start()
            config = dict(baseUrl=f'http://127.0.0.1:{server.server_port}/v1', api='openai-completions',
                          apiKey='unused', models=[dict(id='guard', name='Guard', contextWindow=128000, maxTokens=8192)])
            (Path(home) / 'models.yml').write_text(json.dumps(dict(providers={'local-guard': config})))
            env = dict(HOME=home, PATH=os.environ['PATH'], PI_CODING_AGENT_DIR=home)
            with subprocess.Popen([launcher, '--mode', 'rpc', '--no-tools', '--tools', 'eval,bash,write', '--no-session',
                                   '--model', 'local-guard/guard', '--approval-mode', 'yolo'],
                                  cwd=home, env=env, text=True, start_new_session=True,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as agent:
                cancel_job = '''
const job = await tool.bash({command: "/bin/sleep 8 &"});
const {id, pid} = job.details.backgroundJobs[0];
const stop = await tool.write({path: `proc://${id}/kill`, content: ""});
if (stop.details.proc.cancelled[0].id === id) print(`cancelled:${pid}`);
'''
                server.calls = [('py', f'import os; os.kill({agent.pid}, 15)'),
                                ('js', cancel_job + f'process.kill({agent.pid}, 15)')]
                prompt = json.dumps(dict(type='prompt', id='fixture', message='Run signal fixture.')) + '\n'
                # EOF aborts an active prompt, so keep stdin open until it settles.
                watchdog = Timer(12, agent.kill)
                watchdog.start()
                results = []
                try:
                    agent.stdin.write(prompt)
                    agent.stdin.flush()
                    for line in agent.stdout:
                        frame = json.loads(line)
                        if frame['type'] == 'tool_execution_end':
                            results.append(frame['result'])
                        if frame['type'] == 'prompt_result':
                            break
                    _, stderr = agent.communicate()
                finally:
                    watchdog.cancel()
                    server.shutdown()
            self.assertEqual(agent.returncode, 0, stderr)
            self.assertEqual(len(results), 2, results)
            for result in results:
                self.assertRegex(str(result), r'EPERM|Operation not permitted')
            output = results[1]['content'][0]['text']
            self.assertRegex(output, r'cancelled:\d+')
            child = int(output.split('cancelled:')[1].split()[0])
            self.assertFalse(Path(f'/proc/{child}').exists(), 'owned job survived cancellation')
