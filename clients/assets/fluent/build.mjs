// Regenerate only when updating the artwork. Production builds use the checked-in pack.
// Run with Bun in an isolated directory with the two dependencies in README.md.
import {readdirSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {createRequire} from 'node:module'
const tools = createRequire(join(process.cwd(),'package.json'))
const sharp = tools('sharp')
const dir = join(process.cwd(),'node_modules/@lobehub/fluent-emoji-3d/assets')
const icons = readdirSync(dir).filter(x=>x.endsWith('.webp')).sort().map(name=>{
  const cluster=String.fromCodePoint(...name.split('.')[0].split(/[-_]/).map(s=>parseInt(s,16))) + (name.includes('_')?'\u{e007f}':'')
  return {key:Buffer.from(cluster),name}
}).sort((a,b)=>Buffer.compare(a.key,b.key))
  .filter(({key},i,rows)=>i===0||!rows[i-1].key.equals(key)) // zero-padded aliases
const index = Buffer.alloc(4 + 4*(icons.length+1))
index.writeUInt32LE(icons.length)
let offset = index.length
const pack=[index]
for(const [i,{name,key}] of icons.entries()){
  if(!key.length || key.length>64 || (i>0&&icons[i-1].key.equals(key))) throw Error('Invalid glyph')
  const bitmap = await sharp(join(dir,name)).resize(64,64,{fit:'contain',background:'#00000000'})
    .webp({quality:86,alphaQuality:94,effort:6}).toBuffer()
  index.writeUInt32LE(offset,4+4*i)
  pack.push(Buffer.from([key.length]),key,bitmap)
  offset+=1+key.length+bitmap.length
}
index.writeUInt32LE(offset,4+4*icons.length)
writeFileSync(join(import.meta.dirname,'fluent.pack'),Buffer.concat(pack))
console.log(icons.length,'emoji,',offset,'bytes')
