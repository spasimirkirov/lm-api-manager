import test from 'node:test';
import assert from 'node:assert/strict';
import { allowedServices, guessServices, toggleService, toggleModel, visibleModels, countText, toModels, toServices } from './ticks.js';

test('vision comes with chat, and clearing chat clears vision', () => {
  let s = toggleService({}, 'm', 'vision');
  assert.deepEqual(s, { m: ['chat', 'vision'] });
  s = toggleService(s, 'm', 'chat');
  assert.deepEqual(s, {});
});

test('a service the provider lacks cannot be ticked', () => {
  const s = {};
  assert.equal(toggleService(s, 'm', 'images', ['chat']), s);
});

test('nothing is ticked on its own; a click on the name uses the guess', () => {
  assert.deepEqual(guessServices('flux-schnell'), ['images']);
  assert.deepEqual(guessServices('kokoro-82m'), ['tts']);
  assert.deepEqual(guessServices('qwen2.5-vl-7b'), ['chat', 'vision']);
  assert.deepEqual(guessServices('flux-schnell', ['chat', 'vision']), ['chat']);
  const s = toggleModel({}, 'gpt-4o');
  assert.deepEqual(s, { 'gpt-4o': ['chat', 'vision'] });
  assert.deepEqual(toggleModel(s, 'gpt-4o'), {});
});

test('filter, ticked only and the count', () => {
  const s = { b: ['chat'] };
  assert.deepEqual(visibleModels(['a', 'C'], s), ['a', 'b', 'C']);
  assert.deepEqual(visibleModels(['a', 'C'], s, 'c'), ['C']);
  assert.deepEqual(visibleModels(['a', 'C'], s, '', true), ['b']);
  assert.equal(countText(s, 3), '1 of 3 ticked');
  assert.match(countText({}), /Nothing ticked/);
  assert.deepEqual(toModels(toServices([{ id: 'x', services: ['tts'] }])), [{ id: 'x', services: ['tts'] }]);
});

test('vision can be ticked wherever chat can (DeepSeek lists chat only)', () => {
  assert.deepEqual(allowedServices(['chat']), ['chat', 'vision']);
  assert.deepEqual(allowedServices(['chat', 'tts']), ['chat', 'vision', 'tts']);
  assert.deepEqual(allowedServices(['tts']), ['tts']);
  assert.deepEqual(toggleService({}, 'deepseek-flash', 'vision', allowedServices(['chat'])), {
    'deepseek-flash': ['chat', 'vision'],
  });
});

test('speech recognition models are guessed for Hearing', () => {
  assert.deepEqual(guessServices('whisper-large-v3'), ['stt']);
  assert.deepEqual(guessServices('Systran/faster-whisper-small', ['tts', 'stt']), ['stt']);
  assert.deepEqual(allowedServices(['tts', 'stt']), ['tts', 'stt']);
});
