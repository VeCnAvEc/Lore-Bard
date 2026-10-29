import { createContext, useContext, useState, type ReactNode } from 'react'
import { api, type Entry, type Graph, type Repo } from './api'
import { commitUrl } from './commitLink'
import EntryEditor from './EntryEditor'
import ModuleEditor from './ModuleEditor'
import { errorText, useToast } from './Toasts'

type Open = { kind: 'module'; id: string } | { kind: 'entry'; entry?: Entry; modules?: string[] } | null

type Ctx = {
  editModule: (id: string) => void
  newEntry: (modules?: string[]) => void
  editEntry: (entry: Entry) => void
  deleteEntry: (entry: Entry) => void
  repos: Repo[]
}

const EditorContext = createContext<Ctx | null>(null)

const useEditors = () => {
  const ctx = useContext(EditorContext)
  if (!ctx) throw new Error('EditorProvider is missing')
  return ctx
}

/** Hosts the module/entry editors; `onSaved` reloads data (and opens a saved module). */
export function EditorProvider(props: { graph: Graph; repos: Repo[]; onSaved: (openModule?: string) => void; children: ReactNode }) {
  const { graph, repos, onSaved, children } = props
  const toast = useToast()
  const [open, setOpen] = useState<Open>(null)
  const options = graph.nodes.map((n) => n.id)

  const deleteEntry = async (entry: Entry) => {
    if (!window.confirm(`Удалить запись «${entry.title}»?\nФайл ${entry.file} будет удалён.`)) return
    try {
      await api.deleteEntry(entry.id)
      toast('Запись удалена')
      onSaved()
    } catch (e) {
      toast(errorText(e), 'error')
    }
  }

  const ctx: Ctx = {
    editModule: (id) => setOpen({ kind: 'module', id }),
    newEntry: (modules) => setOpen({ kind: 'entry', modules }),
    editEntry: (entry) => setOpen({ kind: 'entry', entry }),
    deleteEntry,
    repos,
  }

  return (
    <EditorContext.Provider value={ctx}>
      {children}
      {open?.kind === 'module' && (
        <ModuleEditor
          id={open.id}
          options={options}
          repos={repos}
          onDone={(id) => {
            setOpen(null)
            if (id) onSaved(id)
          }}
        />
      )}
      {open?.kind === 'entry' && (
        <EntryEditor
          entry={open.entry}
          modules={open.modules}
          options={options}
          repos={repos}
          onDone={(saved) => {
            setOpen(null)
            if (saved) onSaved()
          }}
        />
      )}
    </EditorContext.Provider>
  )
}

export function NewModuleButton() {
  const { editModule } = useEditors()
  return (
    <button className="link-btn" onClick={() => editModule('')} title="Создать документ модуля">
      + Новый модуль
    </button>
  )
}

export function NewEntryButton({ modules, className = 'btn' }: { modules?: string[]; className?: string }) {
  const { newEntry } = useEditors()
  return (
    <button className={className} onClick={() => newEntry(modules)}>
      + Новая запись
    </button>
  )
}

export function EditModuleButton({ id, create = false }: { id: string; create?: boolean }) {
  const { editModule } = useEditors()
  return (
    <button className={create ? 'btn' : 'btn ghost'} onClick={() => editModule(id)}>
      {create ? 'Создать документ' : 'Редактировать'}
    </button>
  )
}

/** Edit / delete buttons of an entry card. */
export function EntryActions({ entry }: { entry: Entry }) {
  const { editEntry, deleteEntry } = useEditors()
  return (
    <span className="entry-actions">
      <button className="link-btn" onClick={() => editEntry(entry)}>
        изменить
      </button>
      <button className="link-btn danger" onClick={() => deleteEntry(entry)}>
        удалить
      </button>
    </span>
  )
}

/** Commit shas, linked to GitHub/GitLab when the repo url is known. */
export function Commits({ entry }: { entry: Entry }) {
  const { repos } = useEditors()
  return (
    <>
      {entry.commits?.map((c) => {
        const url = commitUrl(repos, entry.modules, c)
        return url ? (
          <a key={c} className="commit small" href={url} target="_blank" rel="noreferrer" title="Открыть коммит">
            <code>{c}</code>
          </a>
        ) : (
          <code key={c} className="small">
            {c}
          </code>
        )
      })}
    </>
  )
}
