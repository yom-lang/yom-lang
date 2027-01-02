"""Compile two independent ABI pairs. No generated declarations or provider SDK."""
import json
from pathlib import Path
import platform
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent


def load(name):
    return json.loads((ROOT / (name + '.json')).read_text(encoding='ascii'))


def golden():
    image = load('expected')['image']
    traces = load('structured')
    if len(traces) != 22 or image['calls'] != 1 or image['size'] != 56:
        raise ValueError('incomplete oracle')
    exports = load('scalar')['exports']
    types = {'version': ([], 'i32'), 'length': (['buffer'], 'u64'),
             'enabled': (['bool'], 'bool'), 'flush': ([], 'void'),
             'mix': (['f64', 'i32'] * 10, 'f64'),
             'limits': ('i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 f32 f64'.split()
                        + ['i32'] * 19, 'void')}
    for name, (args, result) in types.items():
        if exports[name] != dict(symbol='yni4_picture_v1_' + name, result=result,
                                 detail_capacity=0, inputs=[dict(name='x'+str(i), mode='read', type=t)
                                                             for i, t in enumerate(args)]):
            raise ValueError(name)
    return ['image 1 ' + image['frame_hex'], *traces, 'calls 33']


def check(provider, windows):
    expected = golden()
    with tempfile.TemporaryDirectory(prefix='f08-') as tmp:
        obj = 'peer.obj' if windows else 'peer.o'
        exe = Path(tmp).resolve() / ('pair.exe' if windows else 'pair')
        cc = (['cl', '/nologo', '/std:c11', '/MD', '/c', '/Fo'+obj] if windows else
              ['cc', '-std=c11', '-c', '-o', obj])
        rust = ['rustc', '--edition=2021', '-Cpanic=abort', '-Clink-arg='+obj, '-o', exe]
        if provider == 'Rust':
            rust.extend(['--cfg', 'provider'])
        else:
            cc.append('/DPROVIDER' if windows else '-DPROVIDER')
        subprocess.run([*cc, ROOT / 'oracle.c'], cwd=tmp, check=True)
        subprocess.run([*rust, ROOT / 'oracle.rs'], cwd=tmp, check=True)
        for control in range(5):
            lines = subprocess.check_output([exe, str(control)], cwd=tmp, text=True).splitlines()
            want = expected.copy()
            if control == 1:
                want[1] = '0 0 72:8 ' + want[1][4:]
            elif control == 2:
                want[4] = '3 0 0:1 64:1 protocol'
            elif control == 3:
                want[2] = want[2].replace('32:8', '48:8')
            elif control == 4:
                want[-1] = 'calls 34'
            if lines != want or (control and lines == expected):
                raise ValueError(f'{provider} provider control={control}: {lines!r} != {want!r}')
        print(f'{provider} provider: 33 calls, 4 negative controls')


if __name__ == '__main__':
    system = platform.system()
    if system not in ('Linux', 'Windows') or platform.machine().lower() not in ('amd64', 'x86_64'):
        raise SystemExit('requires Linux x64 or Windows x64 MSVC')
    for language in ('C', 'Rust'):
        check(language, system == 'Windows')
