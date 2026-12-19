#!/usr/bin/env node
import { createInterface } from 'node:readline'
import { driveHostImDemo } from './host-im-demo.mjs'

const input = createInterface({ input: process.stdin, crlfDelay: Infinity })
const commands = input[Symbol.asyncIterator]()
try {
  const fixture = await commands.next()
  if (fixture.done) throw new Error('missing Web host fixture')
  await driveHostImDemo(JSON.parse(fixture.value), { [Symbol.asyncIterator]: () => commands },
    (event, payload = '') => process.stdout.write(`WEB_HOST_IM_${event} ${payload}\n`))
} finally {
  input.close()
  process.stdin.pause()
}
