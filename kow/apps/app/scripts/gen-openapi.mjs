#!/usr/bin/env node
// Reads the pinned moss OpenAPI spec and writes a JSON copy into src/admin/api/openapi.json,
// so the API docs page ships no YAML parser in the browser. js-yaml is the build-time
// parser only; it never reaches the client bundle. Regenerate with `npm run gen:docs`
// after copying a new spec (see api/PIN.md).
import { readFile, writeFile } from 'node:fs/promises'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { load } from 'js-yaml'

const here = dirname(fileURLToPath(import.meta.url))
const source = resolve(here, '../../../api/moss-openapi.yaml')
const target = resolve(here, '../src/admin/api/openapi.json')

const yaml = await readFile(source, 'utf8')
const doc = load(yaml)
await writeFile(target, JSON.stringify(doc, null, 2) + '\n')

const bytes = Buffer.byteLength(JSON.stringify(doc, null, 2))
console.log(`wrote ${target} (${(bytes / 1024).toFixed(1)} kB) from ${source}`)
