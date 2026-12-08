// Адаптер тестовых данных для контракта 1.
// Приводит события Python-эталона и Rust к одной наблюдаемой форме:
//  - технические события сессии отбрасываются;
//  - model_call / turn_started  -> turn_started
//  - tool_start / tool_started  -> tool_started (имя инструмента -> shell)
//  - tool_end / tool_finished   -> tool_finished (исход и код при наличии)
//  - подряд идущие text         -> один text
//  - turn_finished              -> отбрасывается (в Python аналога нет)
// Намеренная разница bash/shell нормализуется здесь, а не в ядре.
const fs = require('fs');

function readJsonl(path) {
  return fs.readFileSync(path, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
}

function normPython(events) {
  const out = [];
  for (const e of events) {
    if (e.type === 'session') continue;
    if (e.type === 'model_call') out.push({ kind: 'turn_started' });
    else if (e.type === 'tool_start') out.push({ kind: 'tool_started', name: 'shell', command: String(e.args && e.args.command || '').trim() });
    else if (e.type === 'tool_end') {
      const m = /\[exit (-?\d+)/.exec(e.result || '');
      out.push({ kind: 'tool_finished', outcome: m ? 'exited' : 'unknown', exit_code: m ? Number(m[1]) : null });
    } else if (e.type === 'text') out.push({ kind: 'text', text: e.delta });
    else if (e.type === 'result') out.push({ kind: 'result', text: e.summary });
  }
  return out;
}

function normRust(events) {
  const out = [];
  for (const e of events) {
    if (e.type === 'turn_finished') continue;
    if (e.type === 'turn_started') out.push({ kind: 'turn_started' });
    else if (e.type === 'tool_started') out.push({ kind: 'tool_started', name: 'shell', command: String(e.command || '').trim() });
    else if (e.type === 'tool_finished') out.push({ kind: 'tool_finished', outcome: e.outcome, exit_code: e.exit_code === undefined ? null : e.exit_code });
    else if (e.type === 'text') out.push({ kind: 'text', text: e.delta });
    else if (e.type === 'result') out.push({ kind: 'result', text: e.text });
  }
  return out;
}

// Склеивает подряд идущие text в один, чтобы различия в нарезке дельт не считались расхождением.
function mergeText(items) {
  const out = [];
  for (const item of items) {
    const last = out[out.length - 1];
    if (item.kind === 'text' && last && last.kind === 'text') last.text += item.text;
    else out.push({ ...item });
  }
  return out;
}

const [, , pyPath, rsPath] = process.argv;
const py = mergeText(normPython(readJsonl(pyPath)));
const rs = mergeText(normRust(readJsonl(rsPath)));

const a = JSON.stringify(py, null, 1);
const b = JSON.stringify(rs, null, 1);

if (a === b) {
  console.log('ПАРИТЕТ: совпадает');
  console.log(a);
  process.exit(0);
}

console.log('ПАРИТЕТ: расхождение');
console.log('--- Python ---');
console.log(a);
console.log('--- Rust ---');
console.log(b);
process.exit(1);
