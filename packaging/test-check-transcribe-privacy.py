#!/usr/bin/env python3
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

CHECK = Path(__file__).with_name('check-transcribe-privacy.sh').resolve()


class PrivacyCheck(unittest.TestCase):
    def test_forbidden_sources_and_force_debug_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / 'crates/engine/transcribe.rs'
            source.parent.mkdir(parents=True)
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            cargo = bin_dir / 'cargo'
            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$TREE"\n')
            cargo.chmod(0o755)
            env = dict(os.environ, PATH=f'{bin_dir}:' + os.environ['PATH'], TREE='')

            def run():
                return subprocess.run(['bash', str(CHECK)], cwd=root, env=env, capture_output=True).returncode

            source.write_text('params.set_debug_mode(false);\nparams.set_print_realtime(false);\n')
            self.assertEqual(run(), 0)
            for forbidden in ('tempfile', 'File::create', 'SFSpeechURLRecognitionRequest',
                              'RecognizerIntent', 'VideoFile', 'println!("{}", text)',
                              'tracing::info!(text)', 'params.set_debug_mode(true);',
                              'params.set_print_realtime(true);'):
                with self.subTest(forbidden=forbidden):
                    source.write_text(forbidden + '\n')
                    self.assertNotEqual(run(), 0)
            source.write_text('')
            env['TREE'] = 'whisper-rs feature "force-debug"'
            self.assertNotEqual(run(), 0)
            cargo.write_text('#!/bin/sh\nexit 2\n')
            self.assertNotEqual(run(), 0)


if __name__ == '__main__':
    unittest.main()
