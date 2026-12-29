import { useFileReference } from './FileReferencePreview'
import { parseFileReference } from '@shared/file-reference'
import DOMPurify from 'dompurify'
import { marked } from 'marked'
import { memo, useEffect, useMemo, useState } from 'react'

interface MarkdownMessageProps {
  readonly text: string
}

/** Renders model output as safe, readable Markdown inside the transcript. */
export const MarkdownMessage = memo(function MarkdownMessage({ text }: MarkdownMessageProps): React.JSX.Element {
  const openReference = useFileReference()
  const [renderedText, setRenderedText] = useState(text)
  useEffect(() => {
    if (text === renderedText) return
    const frame = window.requestAnimationFrame(() => setRenderedText(text))
    return () => window.cancelAnimationFrame(frame)
  }, [text, renderedText])
  const links = openReference !== null
  const html = useMemo(() => renderMarkdown(renderedText, links), [renderedText, links])
  return <div className="markdown-message" onClick={event=>{
    const button = event.target instanceof Element ? event.target.closest('button.file-reference-link') : null
    if (!button || !event.currentTarget.contains(button)) return
    const reference=button.getAttribute('data-file-reference') ?? ''
    if (parseFileReference(reference)) openReference?.(reference)
  }} dangerouslySetInnerHTML={{ __html: html }} />
}, (previous, next) => previous.text === next.text)

function renderMarkdown(text: string, links: boolean): string {
  const rendered = marked.parse(text, {
    async: false,
    breaks: true,
    gfm: true
  })

  const sanitized = DOMPurify.sanitize(rendered, {
    FORBID_TAGS: ['button', 'embed', 'form', 'iframe', 'input', 'object', 'script', 'style'],
    FORBID_ATTR: ['autofocus', 'formaction', 'onerror', 'onclick', 'onload']
  })
  if (!links) return sanitized
  const doc = document.createElement('template'); doc.innerHTML = sanitized
  for (const code of doc.content.querySelectorAll('code')) {
    if (code.closest('pre, a') || code.childElementCount || !parseFileReference(code.textContent ?? '')) continue
    const button=document.createElement('button');button.type='button';button.className='file-reference-link';button.textContent=code.textContent;button.setAttribute('data-file-reference',code.textContent ?? '');code.replaceChildren(button)
  }
  for (const anchor of doc.content.querySelectorAll('a[href]')) {
    if (anchor.closest('pre')) continue
    const reference = anchor.getAttribute('href') ?? ''
    if (!parseFileReference(reference)) {
      // Invalid local references must not navigate the Electron document.
      if (!/^(?:https?:|mailto:)/i.test(reference)) anchor.removeAttribute('href')
      continue
    }
    const button=document.createElement('button');button.type='button';button.className='file-reference-link';button.textContent=anchor.textContent;button.setAttribute('data-file-reference',reference);button.setAttribute('title',reference);anchor.replaceWith(button)
  }
  return doc.innerHTML
}
