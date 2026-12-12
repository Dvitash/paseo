"""Exercise the installed OMP engine and libc boundary, not a shell parser."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest


LAUNCHER = Path(__file__).resolve().parents[1] / 'paseo-omp'


@unittest.skipUnless(sys.platform == 'linux' and shutil.which('omp'), 'Spark OMP required')
class SignalGuard(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)
        # An isolated RPC host: no project discovery, credentials, sessions,
        # model requests or running user agents. Every target is a fixture.
        self.env = dict(HOME=home.name, PATH=os.environ['PATH'],
                        PI_CODING_AGENT_DIR=str(self.home / '.omp'), OPENAI_API_KEY='unused')

    def agent(self, *args, **env):
        agent = subprocess.Popen(
            [LAUNCHER, *args, '--no-session', '--no-tools', '--model', 'openai/gpt-4o'],
            cwd=self.home, env={**self.env, **env}, start_new_session=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.close, agent)
        return agent

    def close(self, agent):
        if agent.stdout.closed:
            return
        try:
            _, err = agent.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            agent.kill()
            agent.communicate()
            raise
        self.assertEqual(agent.returncode, 0, err)
        self.assertNotIn('cannot be preloaded', err)

    def bash(self, agent, command):
        agent.stdin.write(json.dumps(dict(type='bash', id='test', command=command)) + '\n')
        agent.stdin.flush()
        for line in agent.stdout:
            frame = json.loads(line)
            if frame.get('id') == 'test':
                self.assertTrue(frame['success'], frame)
                return frame['data']['output']
        self.fail('OMP RPC died during tool execution')

    def test_embedded_and_external_signals_across_projects(self):
        # Cold simultaneous starts exercise atomic publication of the library.
        agent = self.agent('--mode', 'rpc')
        peer = self.agent('--mode=rpc-ui', VERIFY_OMP_ARGS='--no-title')
        self.assertEqual(json.loads(agent.stdout.readline())['type'], 'ready')
        self.assertEqual(json.loads(peer.stdout.readline())['type'], 'ready')
        commands = [
            f'kill -TERM {agent.pid}',
            f'kill -TERM {peer.pid}',
            f'pkill -TERM -P {os.getpid()} -x omp',
            f'/usr/bin/pkill -TERM -P {os.getpid()} -x omp',
            f'/bin/kill -CONT {os.getpid()}',  # probe the disposable test parent
            f'/bin/kill -TERM -- -{peer.pid}',
            f'/bin/bash -c \'target={agent.pid}; eval "kill -TERM $target"\'',
            f'python3 -c "import os; os.killpg({agent.pid}, 15)"',
            f'python3 -c "import os, signal; signal.pidfd_send_signal(os.pidfd_open({peer.pid}), 15)"',
            f'bun -e "process.kill({agent.pid}, 15)"',
        ]
        for cmd in commands:
            with self.subTest(command=cmd):
                result = self.bash(agent, f'{cmd}; echo exit:$?')
                self.assertRegex(result, r'exit:[1-9]')
                self.assertIsNone(peer.poll())
        # The peer's verify argument path must install its own guard too.
        self.assertIn('Operation not permitted', self.bash(peer, f'/bin/kill -TERM {agent.pid}'))
        self.assertIn('alive', self.bash(agent, f'kill -0 {peer.pid} && echo alive'))

    def test_long_omp_arguments_and_orphaned_group_escalation(self):
        agent = self.agent('--mode=rpc')
        self.assertEqual(json.loads(agent.stdout.readline())['type'], 'ready')
        # All processes are disposable. A subreaper lets us wait for and
        # inspect the orphan's exit, rather than relying on timing or PID 1.
        script = self.home / 'group.py'
        script.write_text('''import ctypes, os, signal, subprocess, sys
libc = ctypes.CDLL(None)
assert libc.prctl(36, 1, 0, 0, 0) == 0  # PR_SET_CHILD_SUBREAPER
name_omp = """import ctypes, sys
assert ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0) == 0
print('ready', flush=True)
sys.stdin.read()
"""
for rpc in (False, True):
    args = [sys.executable, '-c', name_omp, '-p', 'x' * 16384]
    if rpc:
        args += ['--mode', 'rpc-ui']
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        assert child.stdout.readline().strip() == b'ready'
        try:
            child.terminate()
            assert not rpc
            assert child.wait(timeout=1) == -signal.SIGTERM
        except PermissionError:
            assert rpc
            child.stdin.close()
            assert child.wait(timeout=1) == 0
print('long arguments classified')
leader_code = """import os, signal
if not os.fork():
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    signal.alarm(5)
    print(os.getpid(), flush=True)
signal.pause()
"""
with subprocess.Popen([sys.executable, '-c', leader_code], start_new_session=True,
                      stdout=subprocess.PIPE) as leader:
    worker = int(leader.stdout.readline())
    os.killpg(leader.pid, signal.SIGTERM)
    assert leader.wait(timeout=1) == -signal.SIGTERM
    try:
        os.killpg(leader.pid, signal.SIGKILL)
    except PermissionError:
        os.kill(worker, signal.SIGKILL)
        os.waitpid(worker, 0)
        raise
    assert os.waitpid(worker, 0)[1] == signal.SIGKILL
print('orphan group cleaned')
''')
        out = self.bash(agent, f'python3 {script}')
        self.assertIn('long arguments classified', out)
        self.assertIn('orphan group cleaned', out)

    def test_child_cleanup_and_user_stop(self):
        agent = self.agent('--mode=rpc')
        self.assertEqual(json.loads(agent.stdout.readline())['type'], 'ready')
        script = self.home / 'cleanup.py'
        script.write_text('''import os, subprocess, signal
child = subprocess.Popen(['sleep', '10'], start_new_session=True)
try:
    os.killpg(child.pid, signal.SIGTERM)
    assert child.wait(timeout=2) == -signal.SIGTERM
    print('group cleaned')
finally:
    if child.poll() is None:
        child.kill()
        child.wait()
''')
        result = self.bash(agent, f'python3 {script}; /bin/bash -c \'sleep 10 & p=$!; kill $p; wait $p; echo child:$?\'')
        self.assertIn('group cleaned', result)
        self.assertIn('child:143', result)
        # The launcher does not become an intermediary or ignore inbound stops.
        agent.terminate()
        agent.communicate(timeout=5)
        self.assertIn(agent.returncode, (-signal.SIGTERM, 0, 128 + signal.SIGTERM))
