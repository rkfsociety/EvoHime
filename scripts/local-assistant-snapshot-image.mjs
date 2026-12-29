// Bounded image projection for the independently approved signed snapshot receipt.
// The owner capture worker and one-use Core receipt remain authoritative.
import { inflateSync } from 'node:zlib'

const APPEARANCE_LIMITS = { maxBytes: 160 * 1024, maxWidth: 960, maxHeight: 720 }
const WINDOW_LIMITS = { maxBytes: 512 * 1024, maxWidth: 1280, maxHeight: 800 }
const signature = Buffer.from([137,80,78,71,13,10,26,10])
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const exactKeys = (x,keys) => Object.keys(x).length===keys.length && keys.every(k=>Object.hasOwn(x,k))
const record = x => x!==null && typeof x==='object' && !Array.isArray(x)

function crc32(data) {
  let crc = 0xffffffff
  for(const byte of data) {
    crc ^= byte
    for(let i=0;i<8;i++) crc=(crc>>>1)^((crc&1)?0xedb88320:0)
  }
  return (crc^0xffffffff)>>>0
}

function allowedAncillaryChunk(code, data, seen) {
  if(seen.has(code)) return false
  if(code==='sRGB') return data.length===1 && data[0]<=3
  if(code==='gAMA') return data.length===4
  if(code==='cHRM') return data.length===32
  if(code==='pHYs') return data.length===9
  return false
}

// Validate bounded PNG chunk framing, CRCs, no ancillary chunks containing
// text/EXIF/profile metadata, strict RGBA/RGB encoding, one image, no trailing data.
// Core and the owner Shell must apply the same limits; MCP doesn't trust a
// claimed width/height or raw input MIME.
export function validSnapshotPng(bytes, width, height, limits = APPEARANCE_LIMITS) {
  const { maxBytes, maxWidth, maxHeight } = limits
  if(!Buffer.isBuffer(bytes)||bytes.length<57||bytes.length>maxBytes
    ||!bytes.subarray(0,8).equals(signature)||!Number.isInteger(width)||!Number.isInteger(height)
    ||width<1||width>maxWidth||height<1||height>maxHeight) return false
  let offset=8, sawHeader=false, sawData=false, finished=false, channels=0
  const seenAncillary=new Set()
  const compressed=[]
  while(offset<bytes.length) {
    if(finished||bytes.length-offset<12)return false
    const length=bytes.readUInt32BE(offset)
    if(length>maxBytes||length>bytes.length-offset-12)return false
    const code=bytes.toString('latin1',offset+4,offset+8)
    const data=bytes.subarray(offset+8,offset+8+length)
    const crc=bytes.readUInt32BE(offset+8+length)
    if(crc32(bytes.subarray(offset+4,offset+8+length))!==crc)return false
    if(!sawHeader) {
      if(code!=='IHDR'||length!==13||data.readUInt32BE(0)!==width||data.readUInt32BE(4)!==height
        ||data[8]!==8||![2,6].includes(data[9])||data[10]!==0||data[11]!==0||data[12]!==0)return false
      channels=data[9]===6?4:3
      sawHeader=true
    } else if(code==='IDAT') {
      if(length===0)return false
      compressed.push(data)
      sawData=true
    } else if(code==='IEND') {
      if(!sawData||length!==0)return false
      finished=true
    } else {
      // Only limited safe color-space / pixel-density markers from Chromium
      // PNG encoding are permitted before pixel data. No text/profile/EXIF.
      if(sawData||!allowedAncillaryChunk(code,data,seenAncillary))return false
      seenAncillary.add(code)
    }
    offset+=12+length
  }
  if(!finished||offset!==bytes.length)return false
  const stride=width*channels+1, expected=stride*height
  try {
    const input=Buffer.concat(compressed)
    const {buffer:pixels,engine}=inflateSync(input,{maxOutputLength:expected,info:true})
    if(engine.bytesWritten!==input.length||pixels.length!==expected)return false
    for(let i=0;i<expected;i+=stride)if(pixels[i]>4)return false
    return true
  } catch { return false }
}

export function projectSnapshotImage(receipt, expectedOperation, expectedNavigation, expectedGeneration, expectedRegion = 'appearance_theme_cards') {
  if(!['appearance_theme_cards','app_window'].includes(expectedRegion)) return null
  const isWindow = expectedRegion === 'app_window'
  const limits = isWindow ? WINDOW_LIMITS : APPEARANCE_LIMITS
  const navMatches = isWindow
    ? (expectedNavigation === null && expectedGeneration === null
      && receipt?.navigation_operation_id === null && receipt?.view_generation === null)
    : (uuid.test(expectedNavigation) && uuid.test(expectedGeneration)
      && receipt?.navigation_operation_id === expectedNavigation && receipt?.view_generation === expectedGeneration)
  if(!uuid.test(expectedOperation)||!navMatches
    ||!record(receipt)||!exactKeys(receipt,['schema_version','operation_id','navigation_operation_id','view_generation','state','region','mime_type','width','height','image_base64'])
    ||receipt.schema_version!==1||receipt.operation_id!==expectedOperation
    ||receipt.state!=='captured'||receipt.region!==expectedRegion||receipt.mime_type!=='image/png'
    ||typeof receipt.image_base64!=='string'||receipt.image_base64.length>Math.ceil(limits.maxBytes/3)*4
    ||!/^[A-Za-z0-9+/]+={0,2}$/.test(receipt.image_base64)) return null
  const bytes=Buffer.from(receipt.image_base64,'base64')
  if(bytes.toString('base64')!==receipt.image_base64||!validSnapshotPng(bytes,receipt.width,receipt.height,limits)) return null
  return {isError:false, content:[
    {type:'text',text:JSON.stringify({schema_version:1,operation_id:expectedOperation,
      navigation_operation_id:expectedNavigation,view_generation:expectedGeneration,
      state:'captured',region:expectedRegion,width:receipt.width,height:receipt.height})},
    {type:'image',mimeType:'image/png',data:receipt.image_base64}
  ]}
}
