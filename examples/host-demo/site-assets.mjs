import { readFile } from 'node:fs/promises'

/** Serves a known demo asset without caching its contents in the browser. */
export async function serveSiteAsset(request, response, site, path) {
  const asset = request.method === 'GET' && site.get(path)
  if (!asset) return false
  const bytes = asset.file ? await readFile(asset.file) : Buffer.from(asset.body)
  response.writeHead(200, { 'content-type': asset.type, 'cache-control': 'no-store', 'content-length': bytes.length })
  response.end(bytes)
  return true
}
