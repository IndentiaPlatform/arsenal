import assert from 'node:assert/strict';
import { test } from 'node:test';
import { claim } from './jobs.mjs';

function graph(mode) {
  const calls = [];
  return {
    ns: 'https://id.indentia.ai/sources/native-registry-test/arsenal/',
    calls,
    async select(query) {
      calls.push(query);
      if (query.includes('registrySettings') && mode !== undefined) {
        return [{ v: JSON.stringify({ key: 'registry-mode', version: 'v1', data: { read_only: mode } }) }];
      }
      return [];
    },
  };
}

test('native worker waits during a registry freeze, including malformed mode records', async () => {
  for (const setting of [true, 'false', null]) {
    const db = graph(setting);
    assert.equal(await claim(db), null);
    assert.equal(db.calls.length, 1);
    assert.match(db.calls[0], /registrySettings/);
  }
});

test('native worker polls its queue by default and when write access is restored', async () => {
  for (const setting of [undefined, false]) {
    const db = graph(setting);
    assert.equal(await claim(db), null);
    assert.equal(db.calls.length, 2);
    assert.match(db.calls[1], /a:queued/);
  }
});
