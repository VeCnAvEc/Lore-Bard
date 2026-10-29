import { useEffect, useMemo, useState } from 'react'
import { api, type Module, type Repo } from './api'
import Markdown from './Markdown'
import Modal, { csv } from './Modal'
import MultiSelect from './MultiSelect'
import { errorText, useToast } from './Toasts'

type Form = { id: string; repo: string; title: string; summary: string; tags: string; paths: string; depends_on: string[]; body: string }

const fromModule = (m: Module): Form => ({
  id: m.id,
  repo: m.repo ?? '',
  title: m.title,
  summary: m.summary ?? '',
  tags: (m.tags ?? []).join(', '),
  paths: (m.paths ?? []).join('\n'),
  depends_on: m.depends_on ?? [],
  body: m.body,
})

const blank = (id: string, repos: Repo[]): Form => ({
  id,
  repo: repos.some((r) => r.name === id.split('/')[0]) ? id.split('/')[0] : '',
  title: '',
  summary: '',
  tags: '',
  paths: '',
  depends_on: [],
  body: '',
})

/** Create (`id` empty or undocumented) or edit a module doc. */
export default function ModuleEditor(props: { id: string; options: string[]; repos: Repo[]; onDone: (savedId: string | null) => void }) {
  const { id, options, repos, onDone } = props
  const toast = useToast()
  const [initial, setInitial] = useState<Form | null>(null)
  const [form, setForm] = useState<Form | null>(null)
  const [isNew, setIsNew] = useState(!id)
  const [saving, setSaving] = useState(false)

  useEffect(() => {
    const start = (f: Form, created: boolean) => {
      setInitial(f)
      setForm(f)
      setIsNew(created)
    }
    if (!id) return start(blank('', repos), true)
    api
      .module(id)
      .then((d) => start(fromModule(d.module), false))
      .catch(() => start(blank(id, repos), true))
    // load once per id: `repos` is a new array after every background reload
  }, [id])

  const dirty = useMemo(() => JSON.stringify(form) !== JSON.stringify(initial), [form, initial])
  if (!form) return null
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm({ ...form, [k]: v })

  const save = async () => {
    const mid = form.id.trim().toLowerCase()
    if (!mid) return toast('Укажите id модуля, например back/auth', 'error')
    setSaving(true)
    try {
      const saved = await api.saveModule(mid, {
        title: form.title.trim(),
        repo: form.repo,
        summary: form.summary.trim(),
        tags: csv(form.tags),
        paths: form.paths.split('\n').map((p) => p.trim()).filter(Boolean),
        depends_on: form.depends_on.filter((d) => d !== mid),
        ...(form.body.trim() || !isNew ? { body: form.body } : {}),
      })
      toast(isNew ? `Модуль ${saved.id} создан` : `Модуль ${saved.id} сохранён`)
      onDone(saved.id)
    } catch (e) {
      toast(errorText(e), 'error')
      setSaving(false)
    }
  }

  return (
    <Modal
      wide
      dirty={dirty}
      onClose={() => onDone(null)}
      title={isNew ? 'Новый модуль' : <>Редактирование · <span className="muted">{form.id}</span></>}
      footer={
        <>
          {dirty && <span className="muted small">Есть несохранённые изменения</span>}
          <button className="btn ghost" onClick={() => (!dirty || window.confirm('Отменить изменения?')) && onDone(null)}>
            Отмена
          </button>
          <button className="btn" disabled={saving} onClick={save}>
            {saving ? 'Сохранение…' : 'Сохранить'}
          </button>
        </>
      }
    >
      <div className="form-grid">
        <label>
          <span>Id</span>
          <input value={form.id} disabled={!isNew || !!id} placeholder="repo/module" onChange={(e) => set('id', e.target.value)} />
        </label>
        <label>
          <span>Репозиторий</span>
          <select value={form.repo} onChange={(e) => set('repo', e.target.value)}>
            <option value="">— по id —</option>
            {repos.map((r) => (
              <option key={r.name}>{r.name}</option>
            ))}
          </select>
        </label>
        <label className="span2">
          <span>Название</span>
          <input value={form.title} onChange={(e) => set('title', e.target.value)} placeholder="Человеческое название модуля" />
        </label>
        <label className="span2">
          <span>Кратко</span>
          <input value={form.summary} onChange={(e) => set('summary', e.target.value)} placeholder="Одна фраза: за что отвечает модуль" />
        </label>
        <label>
          <span>Теги</span>
          <input value={form.tags} onChange={(e) => set('tags', e.target.value)} placeholder="через запятую" />
        </label>
        <label>
          <span>Пути в коде</span>
          <textarea className="mono" rows={2} value={form.paths} onChange={(e) => set('paths', e.target.value)} placeholder="по одному на строку" />
        </label>
        <div className="span2 field">
          <span>Зависит от</span>
          <MultiSelect value={form.depends_on} options={options.filter((o) => o !== form.id)} repos={repos} onChange={(v) => set('depends_on', v)} />
        </div>
      </div>
      <div className="split">
        <div className="field">
          <span>Описание (markdown)</span>
          <textarea
            className="mono body-editor"
            value={form.body}
            onChange={(e) => set('body', e.target.value)}
            placeholder={isNew ? 'Оставьте пустым — будет создан шаблон с разделами' : ''}
          />
        </div>
        <div className="field">
          <span>Предпросмотр</span>
          <div className="preview">
            <Markdown>{form.body}</Markdown>
          </div>
        </div>
      </div>
    </Modal>
  )
}
