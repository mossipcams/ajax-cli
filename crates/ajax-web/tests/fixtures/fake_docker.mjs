#!/usr/bin/env node
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const argv = process.argv.slice(2);
const command = argv[0];

function stateDir(name) {
  return path.join(os.tmpdir(), `ajax-fake-docker-${name}`);
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function ignoreSignals() {
  process.on('SIGTERM', () => {});
  process.on('SIGHUP', () => {});
  setInterval(() => {}, 1000);
}

function runContainer() {
  const nameIndex = argv.indexOf('--name');
  const name = nameIndex >= 0 ? argv[nameIndex + 1] : undefined;
  if (!name) {
    process.stderr.write('fake docker: run requires --name\n');
    process.exit(2);
  }
  const dir = stateDir(name);
  fs.mkdirSync(dir, { recursive: true });
  const script = `
    process.on('SIGTERM', () => {});
    process.on('SIGHUP', () => {});
    setInterval(() => {}, 1000);
  `;
  const container = spawn(process.execPath, ['-e', script], {
    detached: true,
    stdio: 'ignore',
  });
  container.unref();
  fs.writeFileSync(path.join(dir, 'container.pid'), String(container.pid));
  process.stdout.write(`${JSON.stringify({ container: container.pid })}\n`);
  process.stdin.resume();
  process.stdin.on('end', () => {});
  ignoreSignals();
}

function removeContainer() {
  const name = argv[argv.length - 1];
  const dir = stateDir(name);
  const pidFile = path.join(dir, 'container.pid');
  if (fs.existsSync(pidFile)) {
    const pid = Number(fs.readFileSync(pidFile, 'utf8').trim());
    if (Number.isInteger(pid) && pid > 1 && alive(pid)) {
      try {
        process.kill(-pid, 'SIGKILL');
      } catch {
        try {
          process.kill(pid, 'SIGKILL');
        } catch {}
      }
    }
  }
  fs.rmSync(dir, { recursive: true, force: true });
  process.exit(0);
}

if (command === 'run') {
  runContainer();
} else if (command === 'rm') {
  removeContainer();
} else {
  process.stderr.write(`fake docker: unsupported command ${command}\n`);
  process.exit(2);
}
