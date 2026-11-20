// Real official SDK client, against an owned native app and silent local fixture.
import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';
let root = dirname(fileURLToPath(import.meta.url));
while (!existsSync(join(root, 'Cargo.toml')) || !existsSync(join(root, 'apps/desktop-gpui'))) {
  assert.notEqual(dirname(root), root, 'repository root was not found');
  root = dirname(root);
}
const sdk = join(root, 'tmp/mcp-sdk/node_modules/@modelcontextprotocol/sdk/dist/esm/client');
const { Client } = await import(pathToFileURL(join(sdk, 'index.js')));
const { StreamableHTTPClientTransport } = await import(pathToFileURL(join(sdk, 'streamableHttp.js')));
let input = '';
for await (const chunk of process.stdin) input += chunk;
const { port, key, navigation = false } = JSON.parse(input);
const client = new Client({ name: 'lyne-local-acceptance', version: '1' });
const transport = new StreamableHTTPClientTransport(new URL(`http://127.0.0.1:${port}/mcp`), {
  requestInit: { headers: { 'X-MCP-Key': key } },
});
const calls = [];
async function call(name, args = {}) {
  const result = await client.callTool({ name, arguments: args });
  assert.notEqual(result.isError, true, JSON.stringify(result));
  calls.push(name);
  return JSON.parse(result.content[0].text);
}
try {
  await client.connect(transport);
  const { tools } = await client.listTools();
  assert.equal(tools.length, 10);
  const { tracks } = await call('search_library', { query: 'mcp-fixture', limit: 2 });
  assert.equal(tracks.length, 2);
  assert.match(tracks[0].id, /^local:\d+:[a-f0-9]{64}$/);
  if (navigation) {
    const transitions = [];
    for (const [tool, title] of [['next_track', 'mcp-fixture-b'], ['previous_track', 'mcp-fixture-a']]) {
      await call(tool);
      let state;
      for (let i = 0; i < 100; i++) {
        state = await call('get_now_playing');
        if (state.isPlaying && !state.isLoading && state.title === title && state.positionMs >= 200) break;
        await new Promise(resolve => setTimeout(resolve, 100));
      }
      assert.equal(state.title, title);
      assert.equal(state.isPlaying, true);
      transitions.push({ tool, title: state.title });
    }
    await call('stop');
    process.stdout.write(JSON.stringify({ calls, transitions }));
  } else {
  await call('play_track', { id: tracks[0].id });
  let playing;
  for (let i = 0; i < 60; i++) {
    playing = await call('get_playback_status');
    if (playing.isPlaying && !playing.isLoading && playing.positionMs >= 200) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(playing.isPlaying, true);
  assert.equal(playing.isLoading, false);
  assert.ok(playing.positionMs >= 200, 'audio clock must advance before pause/seek');
  await call('pause');
  await call('seek', { positionMs: 3000 });
  let paused;
  for (let i = 0; i < 60; i++) {
    paused = await call('get_now_playing');
    if (paused.isPaused && Math.abs(paused.positionMs - 3000) < 250) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(paused.isPaused, true);
  assert.ok(Math.abs(paused.positionMs - 3000) < 250, JSON.stringify(paused));
  await call('play');
  await call('stop');
  assert.equal(transport.sessionId, undefined);
  process.stdout.write(JSON.stringify({ sdk: '@modelcontextprotocol/sdk@1.32.2', server: client.getServerVersion(),
    tools: tools.map(tool => tool.name), calls, playing: playing.isPlaying,
    paused: paused.isPaused, seekMs: paused.positionMs, retainedSession: false }));
  }
} finally {
  await client.close();
}
