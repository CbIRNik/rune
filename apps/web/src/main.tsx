import React from 'react';
import ReactDOM from 'react-dom/client';
import './styles/theme.css';
import './styles/app.css';
import { I18nProvider } from './i18n';
import { App } from './App';

interface ErrorBoundaryState {
  error: Error | null;
}

class AppErrorBoundary extends React.Component<
  { children: React.ReactNode },
  ErrorBoundaryState
> {
  public state: ErrorBoundaryState = { error: null };

  public static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  public componentDidCatch(error: Error, info: React.ErrorInfo): void {
    console.error('Rune UI uncaught render error:', error, info.componentStack);
  }

  public render(): React.ReactNode {
    if (this.state.error) {
      const msg = this.state.error.message || String(this.state.error);
      return (
        <div
          style={{
            minHeight: '100vh',
            width: '100%',
            background: '#000000',
            color: '#dedad2',
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            justifyContent: 'center',
            padding: '32px 24px',
            textAlign: 'center',
            gap: '14px',
            fontFamily:
              "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif",
          }}
        >
          <div style={{ fontSize: '18px', fontWeight: 600 }}>
            Ошибка отображения интерфейса Rune
          </div>
          <div
            style={{
              fontSize: '13px',
              color: '#e47d7d',
              maxWidth: '460px',
              wordBreak: 'break-word',
              lineHeight: 1.5,
            }}
          >
            {msg}
          </div>
          <button
            type="button"
            onClick={() => window.location.reload()}
            style={{
              marginTop: '8px',
              padding: '10px 20px',
              borderRadius: '10px',
              border: '1px solid rgba(160, 132, 71, 0.5)',
              background: '#a08447',
              color: '#000000',
              fontWeight: 600,
              fontSize: '14px',
              cursor: 'pointer',
            }}
          >
            Перезагрузить
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <AppErrorBoundary>
      <I18nProvider>
        <App />
      </I18nProvider>
    </AppErrorBoundary>
  </React.StrictMode>,
);
