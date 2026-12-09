import { useEffect, useState } from 'react';
import TitleBar from './components/TitleBar';
import Sidebar from './components/Sidebar';
import Transcript from './components/Transcript';
import Composer from './components/Composer';
import {
  CommandPalette,
  DiagnosticsDialog,
  NewTaskDialog,
  PermissionModal,
  SettingsDialog,
} from './components/Modals';
import { useApp } from './lib/store';

/**
 * FORGE shell (§7): title bar → sidebar + transcript + composer, with the
 * permission modal, command palette (Ctrl+K), settings and diagnostics.
 * One bundle serves both Tauri and the browser (§5.1).
 */
export default function App() {
  const load = useApp((s) => s.load);
  const activeId = useApp((s) => s.activeId);
  const toast = useApp((s) => s.toast);
  const settingsOpen = useApp((s) => s.settingsOpen);
  const diagOpen = useApp((s) => s.diagOpen);
  const paletteOpen = useApp((s) => s.paletteOpen);
  const setModal = useApp((s) => s.setModal);
  const [newOpen, setNewOpen] = useState(false);

  useEffect(() => {
    void load();
    const id = window.setInterval(() => void load(), 10_000);
    return () => window.clearInterval(id);
  }, [load]);

  // Global keys: Esc → pause the active turn; Ctrl/Cmd+K → palette.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        const st = useApp.getState();
        const state = st.session?.status.state;
        if (state === 'running' || state === 'waiting_permission') {
          e.preventDefault();
          void st.pause();
        } else if (st.paletteOpen || st.settingsOpen || st.diagOpen) {
          st.setModal('palette', false);
          st.setModal('settings', false);
          st.setModal('diag', false);
        }
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        useApp.getState().setModal('palette', !useApp.getState().paletteOpen);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-zinc-950 text-zinc-200">
      <TitleBar />
      <div className="flex min-h-0 flex-1">
        <Sidebar onNew={() => setNewOpen(true)} />
        <main className="flex min-w-0 flex-1 flex-col">
          {activeId ? (
            <>
              <Transcript />
              <Composer onNewTask={() => setNewOpen(true)} />
            </>
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center">
              <div className="text-5xl">◈</div>
              <h1 className="text-xl font-semibold tracking-tight text-zinc-100">FORGE</h1>
              <p className="max-w-md text-sm text-zinc-500">
                A coding agent on your own computer. The model runs through an official API (Gemini,
                OpenRouter) or locally with Ollama; every edit, command and approval happens here —
                visible, pausable, logged.
              </p>
              <button
                onClick={() => setNewOpen(true)}
                className="rounded-lg bg-amber-500/90 px-4 py-2 text-sm font-medium text-zinc-950 hover:bg-amber-400"
              >
                Start a task
              </button>
            </div>
          )}
        </main>
      </div>

      <PermissionModal />
      <NewTaskDialog open={newOpen} onClose={() => setNewOpen(false)} />
      <SettingsDialog open={settingsOpen} onClose={() => setModal('settings', false)} />
      <DiagnosticsDialog open={diagOpen} onClose={() => setModal('diag', false)} />
      <CommandPalette open={paletteOpen} onClose={() => setModal('palette', false)} />

      {toast && (
        <div className="fixed bottom-4 left-1/2 z-[60] max-w-[90vw] -translate-x-1/2 rounded-lg border border-zinc-700 bg-zinc-900 px-4 py-2 text-sm text-zinc-200 shadow-xl">
          {toast}
        </div>
      )}
    </div>
  );
}
