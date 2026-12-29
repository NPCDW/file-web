declare module 'monaco-editor/esm/vs/editor/editor.api' {
  export const editor: typeof import('monaco-editor').editor
  export const languages: typeof import('monaco-editor').languages
  export const Uri: typeof import('monaco-editor').Uri
}

declare module 'monaco-editor/esm/vs/language/*/monaco.contribution' {}

interface MonacoWorkerEnvironment {
  getWorker(workerId: string, label: string): Worker
}

declare var MonacoEnvironment: MonacoWorkerEnvironment | undefined
