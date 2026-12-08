import test from 'node:test';
import assert from 'node:assert/strict';
import { joinBaseUrl, splitBaseUrl } from './endpoint.js';

test('a base URL splits into address, port and path', () => {
  assert.deepEqual(splitBaseUrl('http://192.168.1.20:1234/v1'), { address: 'http://192.168.1.20', port: '1234', path: '/v1' });
  assert.deepEqual(splitBaseUrl('https://api.openai.com/v1'), { address: 'https://api.openai.com', port: '', path: '/v1' });
  assert.deepEqual(splitBaseUrl(''), { address: '', port: '', path: '' });
});

test('address, port and path join back', () => {
  assert.deepEqual(joinBaseUrl({ address: 'http://localhost', port: '1234', path: '/v1' }), { ok: true, url: 'http://localhost:1234/v1' });
  assert.deepEqual(joinBaseUrl({ address: '192.168.1.20', port: '11434', path: 'v1' }), { ok: true, url: 'http://192.168.1.20:11434/v1' });
  assert.deepEqual(joinBaseUrl({ address: 'api.example.com', port: '', path: '/v1/' }), { ok: true, url: 'https://api.example.com/v1' });
  assert.deepEqual(joinBaseUrl({ address: 'laptop', port: '1234', path: '' }), { ok: true, url: 'http://laptop:1234' });
  assert.equal(joinBaseUrl({ address: '', port: '1', path: '' }).error, 'address');
  assert.equal(joinBaseUrl({ address: 'localhost', port: '99999', path: '' }).error, 'port');
});
