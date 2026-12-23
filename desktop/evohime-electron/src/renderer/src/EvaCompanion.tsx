import { useEffect, useId, useRef, useState, type CSSProperties } from 'react'
import type { CoreEvent } from '@shared/api'
import { useT } from './i18n'
import evaPortrait from './assets/updater-eva-hero.jpg'
import type { ThemeStyle } from './appearance'

export type EvaMood = 'idle' | 'queued' | 'sleeping' | 'thinking' | 'working' | 'hive' | 'speaking' | 'waiting' | 'success' | 'error' | 'offline'

/** Only current, explicitly scoped task events may change the companion pose. */
export function evaMood(connected: boolean, running: boolean, taskId: string | null, events: readonly CoreEvent[], approval: boolean): EvaMood {
  if (!connected) return 'offline'
  if (!taskId) return 'idle'
  if (approval) return 'waiting'
  const scoped = events.filter(event => event.taskId === taskId)
  const latest = scoped.find(event => [
    'model.context', 'model.trace', 'tool.started', 'tool.output', 'child.workflow',
    'task.queued', 'task.running', 'agent.message.delta', 'task.completed', 'task.failed', 'task.stopped', 'task.started'
  ].includes(event.eventType))
  if (!running) {
    if (latest?.eventType === 'task.failed') return 'error'
    if (latest?.eventType === 'task.completed') return 'success'
    return 'idle'
  }
  switch (latest?.eventType) {
    case 'task.queued': return 'queued'
    case 'child.workflow': return 'hive'
    case 'tool.started': return 'working'
    case 'agent.message.delta': return 'speaking'
    case 'task.failed': return 'error'
    default: return 'thinking'
  }
}

const moodLabel: Record<EvaMood,string> = {
  idle:'Ева рядом', queued:'Ожидаю очередь', sleeping:'Отдыхаю, задач нет', thinking:'Обдумываю задачу', working:'Использую инструменты',
  hive:'Координирую Улей', speaking:'Формирую ответ', waiting:'Жду решения',
  success:'Задача выполнена', error:'Произошла ошибка', offline:'Core недоступен'
}

/** Quiet, presentation-only speech from the current Core state. */
export function evaSpeechPriority(mood: EvaMood): 'quiet' | 'activity' | 'important' {
  switch (mood) {
    case 'idle': case 'sleeping': return 'quiet'
    case 'waiting': case 'success': case 'error': case 'offline': return 'important'
    default: return 'activity'
  }
}

interface Props {
  readonly mood: EvaMood
  /** Empty-chat portrait size; active conversations reserve a compact stage. */
  readonly prominent?: boolean
  readonly journalOpen?: boolean
  readonly onJournalToggle?: () => void
  readonly appearance?: Pick<ThemeStyle,'companionEnabled'|'companionSize'|'companionIntensity'|'reduceMotion'> | undefined
}

/** Local portrait using the canonical installer art; vector fallback keeps the original motion rig. */
export function EvaCompanion({mood:coreMood,appearance,prominent=false,journalOpen,onJournalToggle}: Props): React.JSX.Element | null {
  const t=useT()
  const id=useId()
  const [portraitFailed,setPortraitFailed]=useState(false)
  const [pose,setPose]=useState({x:0,y:0})
  const [bubble,setBubble]=useState(false)
  const [automaticBubble,setAutomaticBubble]=useState<EvaMood|null>(null)
  const lastSpeech=useRef<number|null>(null)
  const [asleep,setAsleep]=useState(false)
  const [wakeRevision,setWakeRevision]=useState(0)
  const [visible,setVisible]=useState(()=>document.visibilityState!=='hidden')
  const mood=coreMood==='idle'&&asleep?'sleeping':coreMood
  useEffect(()=>{
    const update=()=>setVisible(document.visibilityState!=='hidden')
    document.addEventListener('visibilitychange',update)
    return ()=>document.removeEventListener('visibilitychange',update)
  },[])
  useEffect(()=>{
    setAsleep(false)
    if(coreMood!=='idle'||!visible||appearance?.companionEnabled===false)return
    const timeout=window.setTimeout(()=>setAsleep(true),45000)
    return ()=>window.clearTimeout(timeout)
  },[coreMood,visible,wakeRevision,appearance?.companionEnabled])
  useEffect(()=>{
    setAutomaticBubble(null)
    const priority=evaSpeechPriority(coreMood)
    if(!visible||appearance?.companionEnabled===false||priority==='quiet')return
    let hide:number|undefined
    const show=window.setTimeout(()=>{
      const now=Date.now()
      if(priority==='activity'&&lastSpeech.current!==null&&now-lastSpeech.current<6000)return
      lastSpeech.current=now
      setAutomaticBubble(coreMood)
      hide=window.setTimeout(()=>setAutomaticBubble(null),3200)
    },priority==='important'?150:450)
    return ()=>{window.clearTimeout(show);if(hide!==undefined)window.clearTimeout(hide)}
  },[coreMood,visible,appearance?.companionEnabled])
  const wake=()=>{if(coreMood==='idle'){setAsleep(false);setWakeRevision(value=>value+1)}}
  const enabled=appearance?.companionEnabled !== false
  const size=appearance?.companionSize ?? 72
  const intensity=Math.max(0,Math.min(1,(appearance?.companionIntensity ?? 50)/100))
  const motion=appearance?.reduceMotion !== true && intensity>0 && visible && mood!=='sleeping'
  if(!enabled)return null
  const speechVisible=!onJournalToggle&&visible&&(bubble||automaticBubble===coreMood)
  const style={'--eva-size':`${size}px`,'--eva-motion':intensity,'--eva-look-x':`${motion?pose.x*intensity*3:0}px`,'--eva-look-y':`${motion?pose.y*intensity*2:0}px`} as CSSProperties
  const face=mood==='sleeping'?'M53 82 Q60 84 67 82':mood==='error'||mood==='offline'?'M51 85 Q60 81 69 85':mood==='speaking'?'M50 82 Q60 77 70 82 Q60 93 50 82Z':'M49 81 Q60 93 71 81'
  return <button type="button" className={`eva-companion eva-companion--${mood}${prominent?' eva-companion--prominent':''}${motion?'':' eva-companion--still'}`} style={style}
    aria-label={t(moodLabel[mood])} title={t(moodLabel[mood])} aria-expanded={journalOpen ?? speechVisible}
    onClick={()=>{wake();if(onJournalToggle)onJournalToggle();else setBubble(value=>!value)}} onPointerEnter={wake} onFocus={wake}
    onPointerMove={event=>{if(!motion)return;const rect=event.currentTarget.getBoundingClientRect();setPose({x:Math.max(-1,Math.min(1,(event.clientX-rect.x)/Math.max(1,rect.width)*2-1)),y:Math.max(-1,Math.min(1,(event.clientY-rect.y)/Math.max(1,rect.height)*2-1))})}}
    onPointerLeave={()=>{setPose({x:0,y:0});setBubble(false)}} onBlur={()=>setBubble(false)}>
    {!portraitFailed ? <span className="eva-companion__portrait" aria-hidden="true"><img src={evaPortrait} alt="" draggable={false} onError={()=>setPortraitFailed(true)}/></span> : <svg viewBox="0 0 120 140" aria-hidden="true" focusable="false" className="eva-companion__art">
      <defs>
        <linearGradient id={id+'hair'} x1="0" x2="0.85" y1="0" y2="1"><stop stopColor="#f3edff"/><stop offset=".54" stopColor="#b9b1e2"/><stop offset="1" stopColor="#6d83b7"/></linearGradient>
        <linearGradient id={id+'coat'} x1="0" x2="1" y1="0" y2="1"><stop stopColor="#4d4166"/><stop offset="1" stopColor="#211c35"/></linearGradient>
        <radialGradient id={id+'iris'}><stop stopColor="#c9a7ff"/><stop offset="1" stopColor="#7851c5"/></radialGradient>
      </defs>
      <g className="eva-companion__body">
        <path d="M22 135Q19 105 44 99L48 87H72L77 99Q104 105 100 135Z" fill={`url(#${id}coat)`} stroke="#526785" strokeWidth="1.5"/>
        <path d="M47 94Q59 104 73 94L82 107L67 135H53L38 107Z" fill="#19263c"/>
        <path d="M47 96L55 120L60 128L65 120L73 96" fill="none" stroke="#b7aaff" strokeWidth="2"/>
        <path d="M25 121L40 109M95 121L80 109" stroke="#c7b8ef" strokeWidth="2" strokeLinecap="round"/>
        <path d={mood==='working'||mood==='hive'?'M88 128Q100 119 100 105L107 103L111 112Q106 132 94 137Z':'M91 125Q100 128 100 137H84Z'} fill="#31455e" stroke="#607da4"/>
      </g>
      <g className="eva-companion__head">
        <g className="eva-companion__hair-tail">
          <path d="M23 31Q15 48 19 77Q12 91 25 103L39 95L82 95Q106 88 102 59Q106 32 84 19L36 18Z" fill={`url(#${id}hair)`} stroke="#7f79bb" strokeWidth="1.5"/>
        </g>
        <path d="M45 85V97Q60 106 75 97V85" fill="#efc7c7" stroke="#c692ad"/>
        <path d="M30 50Q32 24 61 24Q91 24 92 52L91 66Q88 88 61 98Q34 88 31 66Z" fill="#ffddd0" stroke="#b88bb0" strokeWidth="1.3"/>
        <ellipse cx="31" cy="68" rx="4" ry="7" fill="#efc3c6"/><ellipse cx="91" cy="68" rx="4" ry="7" fill="#efc3c6"/>
        <path d="M34 53Q43 46 51 51M69 51Q78 46 86 53" fill="none" stroke="#976c9a" strokeWidth="1.6" strokeLinecap="round"/>
        <g className="eva-companion__eyes">
          <path d="M33 62Q43 52 54 61Q46 75 34 68Z" fill="#fff5ff" stroke="#543858" strokeWidth="1.3"/>
          <path d="M66 61Q77 52 87 62L86 68Q74 75 66 61Z" fill="#fff5ff" stroke="#543858" strokeWidth="1.3"/>
          <g className="eva-companion__pupils"><ellipse cx="45" cy="63" rx="6" ry="7" fill={`url(#${id}iris)`}/><ellipse cx="77" cy="63" rx="6" ry="7" fill={`url(#${id}iris)`}/><ellipse cx="45" cy="63" rx="2.8" ry="5" fill="#332653"/><ellipse cx="77" cy="63" rx="2.8" ry="5" fill="#332653"/><circle cx="43" cy="60" r="1.9" fill="#fff"/><circle cx="75" cy="60" r="1.9" fill="#fff"/><circle cx="48" cy="67" r=".8" fill="#ead9ff"/><circle cx="80" cy="67" r=".8" fill="#ead9ff"/></g>
        </g>
        <path d="M60 68L58 73L62 74" fill="none" stroke="#d6a2a3" strokeWidth="1.2" strokeLinecap="round"/>
        <ellipse cx="37" cy="77" rx="5" ry="1.7" fill="#f3a5b2" opacity=".35"/><ellipse cx="84" cy="77" rx="5" ry="1.7" fill="#f3a5b2" opacity=".35"/>
        <path className="eva-companion__mouth" d={face} fill={mood==='speaking'?'#9b5670':'none'} stroke="#a56d84" strokeWidth="1.8" strokeLinecap="round"/>
        <g className="eva-companion__fringe">
          <path d="M22 52Q14 15 46 12Q58 -1 79 11Q109 18 98 57L92 70L88 39Q79 30 72 26Q70 40 56 48L61 29Q49 47 33 51L28 65Z" fill={`url(#${id}hair)`} stroke="#8a82bc" strokeWidth="1.4"/>
          <path d="M26 42Q31 21 48 16M36 40Q57 20 57 13M74 14Q96 29 94 48" fill="none" stroke="#f8f2ff" strokeWidth="1.8" strokeLinecap="round" opacity=".78"/>
          <path d="M84 26L96 34L89 46L77 38Z" fill="#233956" stroke="#8195e0" strokeWidth="1.5"/><path d="M84 30L91 35L87 41L81 37Z" fill="#e49cff" stroke="#61ddf3"/>
        </g>
      </g>
    </svg>}
    <span className="eva-companion__state-dot" aria-hidden="true"/>
    {speechVisible?<span className="eva-companion__bubble">{t(moodLabel[mood])}</span>:null}
  </button>
}
