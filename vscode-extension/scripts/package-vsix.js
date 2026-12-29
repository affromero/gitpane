'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const targets = {
  'darwin-arm64': { platform: 'darwin', arch: 'arm64', rust: 'aarch64-apple-darwin' },
  'darwin-x64': { platform: 'darwin', arch: 'x64', rust: 'x86_64-apple-darwin' },
  'linux-arm64': { platform: 'linux', arch: 'arm64', rust: 'aarch64-unknown-linux-gnu' },
  'linux-x64': { platform: 'linux', arch: 'x64', rust: 'x86_64-unknown-linux-gnu' },
  'win32-x64': { platform: 'win32', arch: 'x64', rust: 'x86_64-pc-windows-msvc' }
};

function command(program, args, options = {}) {
  const result = spawnSync(program, args, options);
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = result.stderr?.toString().trim();
    throw new Error(`${program} failed with exit code ${result.status}${detail ? `: ${detail}` : ''}`);
  }
  return result.stdout;
}

function parseArgs(args) {
  let targetName, outputArg, glibc;
  for (let index = 0; index < args.length; index++) {
    const flag = args[index];
    if (flag === '--target' && targetName === undefined && index + 1 < args.length) {
      targetName = args[++index];
    } else if (flag === '--out' && outputArg === undefined && index + 1 < args.length) {
      outputArg = args[++index];
    } else if (flag === '--glibc' && glibc === undefined && index + 1 < args.length) {
      glibc = args[++index];
    } else {
      throw new Error('Usage: node scripts/package-vsix.js --target <platform> --out <path.vsix> [--glibc <version>]');
    }
  }
  if (targetName === undefined || outputArg === undefined) {
    throw new Error('Usage: node scripts/package-vsix.js --target <platform> --out <path.vsix> [--glibc <version>]');
  }
  return { targetName, outputArg, glibc };
}

function main(args) {
  const { targetName, outputArg, glibc } = parseArgs(args);
  const target = targets[targetName];
  if (!Object.hasOwn(targets, targetName)) {
    throw new Error(`Unsupported target ${targetName}. Choose: ${Object.keys(targets).join(', ')}`);
  }
  if (glibc !== undefined) {
    if (target.platform !== 'linux') {
      throw new Error(`--glibc is only supported for Linux targets, not ${targetName}.`);
    }
    if (!/^\d+\.\d+(?:\.\d+)?$/.test(glibc)) {
      throw new Error(`Invalid --glibc version: ${glibc}`);
    }
  }
  if (target.platform !== process.platform || target.arch !== process.arch) {
    throw new Error(`Target ${targetName} must be built on the same OS and architecture; this host is ${process.platform}-${process.arch}.`);
  }
  if (target.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime) {
    throw new Error('Linux packages require a glibc host; Alpine/musl is not supported.');
  }
  if (Number(process.versions.node.split('.')[0]) < 22) {
    throw new Error('Packaging requires Node.js 22 or newer.');
  }

  const output = path.resolve(outputArg);
  if (fs.existsSync(output)) throw new Error(`Output already exists: ${output}`);
  if (!fs.existsSync(path.dirname(output))) throw new Error(`Output directory does not exist: ${path.dirname(output)}`);

  const extension = path.resolve(__dirname, '..');
  const repository = path.resolve(extension, '..');
  const metadata = command('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {
    cwd: repository, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024
  });
  const targetDir = JSON.parse(metadata).target_directory;
  if (glibc !== undefined) {
    command('cargo', ['zigbuild', '--locked', '--release', '--target', `${target.rust}.${glibc}`], {
      cwd: repository, stdio: 'inherit'
    });
  } else {
    command('cargo', ['build', '--locked', '--release', '--target', target.rust], {
      cwd: repository, stdio: 'inherit'
    });
  }

  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'gitpane-vsix-'));
  try {
    const staging = path.join(temp, 'extension');
    fs.mkdirSync(staging, { recursive: true });
    const translations = fs.readdirSync(extension).filter(name => /^package\.nls(?:\..+)?\.json$/.test(name));
    for (const name of ['package.json', 'README.md', ...translations]) {
      fs.copyFileSync(path.join(extension, name), path.join(staging, name));
    }
    fs.cpSync(path.join(extension, 'src'), path.join(staging, 'src'), { recursive: true });
    fs.cpSync(path.join(extension, 'media'), path.join(staging, 'media'), { recursive: true });
    fs.copyFileSync(path.join(repository, 'LICENSE'), path.join(staging, 'LICENSE'));
    fs.mkdirSync(path.join(staging, 'bin'));
    const executable = target.platform === 'win32' ? 'gitpane.exe' : 'gitpane';
    const bundled = path.join(staging, 'bin', executable);
    fs.copyFileSync(path.join(targetDir, target.rust, 'release', executable), bundled);
    if (target.platform !== 'win32') fs.chmodSync(bundled, 0o755);

    // Windows shell arguments are fixed or selected from the target allowlist.
    command(process.platform === 'win32' ? 'npx.cmd' : 'npx', [
      '--yes', '@vscode/vsce@4.1.0', 'package', '--no-dependencies',
      '--target', targetName, '--out', 'gitpane.vsix'
    ], { cwd: staging, stdio: 'inherit', shell: process.platform === 'win32' });
    fs.copyFileSync(path.join(staging, 'gitpane.vsix'), output, fs.constants.COPYFILE_EXCL);
    process.stdout.write(`VSIX written to ${output}\n`);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
}

try {
  main(process.argv.slice(2));
} catch (error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}
