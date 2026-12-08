// Mock-провайдер для контракта 1: одинаковые ответы, разные имена инструмента
// (bash для Python-эталона, shell для Rust) — адаптер нормализует это.
const http = require('http');

const state = { py: 0, rs: 0 };

function sse(res, chunks) {
  res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Connection': 'close', 'Cache-Control': 'no-cache' });
  for (const c of chunks) res.write(c + '\n\n');
  res.write('data: [DONE]\n\n');
  res.end();
}

const server = http.createServer((req, res) => {
  const url = req.url || '';
  if (url.endsWith('/models')) {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ object: 'list', data: [{ id: 'test-model', object: 'model' }] }));
    return;
  }
  if (!url.includes('/chat/completions')) { res.writeHead(404); res.end(); return; }

  let body = '';
  req.on('data', (d) => { body += d; });
  req.on('end', () => {
    const kind = url.includes('/py/') ? 'py' : 'rs';
    const toolName = kind === 'py' ? 'bash' : 'shell';
    const step = state[kind]++;
    if (process.env.FH_MOCK_VERBOSE) console.log(kind, step, body.slice(0, 120));

    if (step % 2 === 0) {
      const call = {
        choices: [{
          index: 0,
          delta: { tool_calls: [{ index: 0, id: 'call_1', type: 'function', function: { name: toolName, arguments: JSON.stringify({ command: 'echo hi' }) } }] },
          finish_reason: 'tool_calls'
        }]
      };
      sse(res, ['data: ' + JSON.stringify(call)]);
    } else {
      const text = { choices: [{ index: 0, delta: { content: 'готово' }, finish_reason: 'stop' }] };
      sse(res, ['data: ' + JSON.stringify(text)]);
    }
  });
});

const port = Number(process.env.FH_MOCK_PORT || 9099);
server.listen(port, '0.0.0.0', () => console.log('mock on 0.0.0.0:' + port));
