import { useMemo, useState } from 'react'
import { api, ENTRY_KINDS, formatDate, type Entry, type Repo } from './api'
import Markdown from './Markdown'
import Modal, { csv } from './Modal'
import MultiSelect from './MultiSelect'
import { errorText, useToast } from './Toasts'

const SECTIONS = [
  ['request', 'Request', 'Запрос — что попросили'],
  ['reason', 'Reason', 'Причина — почему это понадобилось'],
  ['response', 'Response', 'Ответ — что решили / ответили'],
  ['changes', 'Changes', 'Изменения — что и где поменяли'],
  ['notes', 'Notes', 'Заметки'],
] as const

type Key = (typeof SECTIONS)[number][0]
type Sections = Record<Key, string>

const emptySections = (): Sections => ({ request: '', reason: '', response: '', changes: '', notes: '' })

const stripH1 = (body: string) => body.replace(/^\s*# .*\n*/, '')

/** Splits a body made only of the standard `## Request` … `## Notes` sections; null otherwise. */
function parseSections(md: string): Sections | null {
  const parts = stripH1(md).split(/^## +(.+?)[ \t]*$/m)
  if (parts[0].trim()) return null
  const out = emptySections()
  for (let i = 1; i < parts.length; i += 2) {
    const s = SECTIONS.find(([, h]) => h.toLowerCase() === parts[i].toLowerCase())
    if (!s || out[s[0]]) return null
    out[s[0]] = parts[i + 1].trim()
  }
  return out
}

const composeSections = (s: Sections) =>
  SECTIONS.filter(([k]) => s[k].trim())
    .map(([k, h]) => `## ${h}\n\n${s[k].trim()}\n`)
    .join('\n')

const localNow = () => {
  const d = new Date()
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
}

type Form = { title: string; kind: string; modules: string[]; tags: string; commits: string; date: string; raw: boolean; body: string; sections: Sections }

function initialForm(entry: Entry | undefined, modules: string[]): Form {
  if (!entry) {
    return { title: '', kind: 'note', modules, tags: '', commits: '', date: localNow(), raw: false, body: '', sections: emptySections() }
  }
  const sections = parseSections(entry.body)
  return {
    title: entry.title,
    kind: entry.kind,
    modules: entry.modules ?? [],
    tags: (entry.tags ?? []).join(', '),
    commits: (entry.commits ?? []).join(', '),
    date: '',
    raw: !sections,
    body: stripH1(entry.body).trim(),
    sections: sections ?? emptySections(),
  }
}

/** Create a log entry (optionally prefilled with modules) or edit an existing one. */
export default function EntryEditor(props: { entry?: Entry; modules?: string[]; options: string[]; repos: Repo[]; onDone: (saved: boolean) => void }) {
  const { entry, options, repos, onDone } = props
  const toast = useToast()
  const [initial] = useState(() => initialForm(entry, props.modules ?? []))
  const [form, setForm] = useState(initial)
  const [saving, setSaving] = useState(false)
  const dirty = useMemo(() => JSON.stringify(form) !== JSON.stringify(initial), [form, initial])
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }))

  const toggleRaw = () => {
    if (!form.raw) return setForm({ ...form, raw: true, body: composeSections(form.sections) })
    const sections = parseSections(form.body)
    if (!sections) return toast('Текст не раскладывается на разделы Request / Reason / Response / Changes / Notes', 'error')
    setForm({ ...form, raw: false, sections })
  }

  const save = async () => {
    if (!form.title.trim()) return toast('Укажите заголовок записи', 'error')
    const common = { title: form.title.trim(), kind: form.kind, modules: form.modules, tags: csv(form.tags), commits: csv(form.commits) }
    setSaving(true)
    try {
      if (entry) {
        await api.updateEntry(entry.id, { ...common, body: form.raw ? form.body : composeSections(form.sections) })
        toast('Запись сохранена')
      } else {
        const date = form.date ? new Date(form.date).toISOString() : undefined
        await api.createEntry({ ...common, date, ...(form.raw ? { body: form.body } : form.sections) })
        toast('Запись добавлена')
      }
      onDone(true)
    } catch (e) {
      toast(errorText(e), 'error')
      setSaving(false)
    }
  }

  return (
    <Modal
      wide={form.raw}
      dirty={dirty}
      onClose={() => onDone(false)}
      title={entry ? 'Редактирование записи' : 'Новая запись'}
      footer={
        <>
          <button className="btn ghost" onClick={toggleRaw} title="Переключить режим ввода">
            {form.raw ? 'По разделам' : 'Markdown'}
          </button>
          <span className="grow" />
          {dirty && <span className="muted small">Есть несохранённые изменения</span>}
          <button className="btn ghost" onClick={() => (!dirty || window.confirm('Отменить изменения?')) && onDone(false)}>
            Отмена
          </button>
          <button className="btn" disabled={saving} onClick={save}>
            {saving ? 'Сохранение…' : 'Сохранить'}
          </button>
        </>
      }
    >
      <div className="form-grid">
        <label className="span2">
          <span>Заголовок</span>
          <input autoFocus value={form.title} onChange={(e) => set('title', e.target.value)} placeholder="Что сделано — одной фразой" />
        </label>
        <label>
          <span>Тип</span>
          <select value={form.kind} onChange={(e) => set('kind', e.target.value)}>
            {ENTRY_KINDS.map((k) => (
              <option key={k}>{k}</option>
            ))}
          </select>
        </label>
        <label>
          <span>Дата</span>
          {entry ? (
            <input value={formatDate(entry.date)} disabled title="Дата и файл записи не меняются" />
          ) : (
            <input type="datetime-local" value={form.date} onChange={(e) => set('date', e.target.value)} />
          )}
        </label>
        <div className="span2 field">
          <span>Модули</span>
          <MultiSelect value={form.modules} options={options} repos={repos} onChange={(v) => set('modules', v)} />
        </div>
        <label>
          <span>Теги</span>
          <input value={form.tags} onChange={(e) => set('tags', e.target.value)} placeholder="через запятую" />
        </label>
        <label>
          <span>Коммиты</span>
          <input className="mono" value={form.commits} onChange={(e) => set('commits', e.target.value)} placeholder="sha через запятую" />
        </label>
      </div>
      {form.raw ? (
        <div className="split">
          <div className="field">
            <span>Текст (markdown)</span>
            <textarea className="mono body-editor" value={form.body} onChange={(e) => set('body', e.target.value)} />
          </div>
          <div className="field">
            <span>Предпросмотр</span>
            <div className="preview">
              <Markdown>{form.body}</Markdown>
            </div>
          </div>
        </div>
      ) : (
        SECTIONS.map(([k, h, hint]) => (
          <label key={k} className="field">
            <span>
              {h} <span className="muted">· {hint}</span>
            </span>
            <textarea rows={k === 'request' || k === 'changes' ? 4 : 3} value={form.sections[k]} onChange={(e) => set('sections', { ...form.sections, [k]: e.target.value })} />
          </label>
        ))
      )}
    </Modal>
  )
}
