import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';

import type { AppSettings } from '../../types';
import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import { runA11yCheck } from '../../test/a11y';
import { MonitorPanel } from './MonitorPanel';

const { listLlmLogs } = vi.hoisted(() => ({ listLlmLogs: vi.fn() }));

vi.mock('../../api', () => ({
  getLlmLog: vi.fn(),
  listLlmLogs,
}));

const settings: AppSettings = {
  host: '127.0.0.1',
  port: 4311,
  log_level: 'info',
  avatar_icon: 'bot',
  avatar_color: '#07c160',
  language: 'zh',
  request_timeout_seconds: 30,
  request_retry_attempts: 2,
  context_compress_threshold_percent: 80,
  goal_loop_iterations: 10000,
  llm_log_enabled: true,
  conversation_title_provider_id: null,
  conversation_title_model_id: null,
};

beforeEach(() => {
  sessionStorage.clear();
  localStorage.setItem('weiagent-locale', 'en');
  listLlmLogs.mockResolvedValue({
    items: [],
    total: 0,
    offset: 0,
    limit: 10,
    agent_stats: [],
    model_stats: [{
      model_key: 'provider:model',
      provider_name: 'Provider',
      model_id: 'model',
      request_count: 1,
      latest_at: '2026-08-04T00:00:00.000Z',
    }],
    summary: {
      request_count: 0,
      success_count: 0,
      error_count: 0,
      input_tokens: 0,
      output_tokens: 0,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      cost_usd: 0,
    },
  });
});

function renderMonitor() {
  return render(<I18nProvider><FeedbackProvider><MonitorPanel agents={[]} providers={[]} settings={settings} onSettingsSave={async (value) => value} onOpenMain={() => {}} onBackToList={() => {}} /></FeedbackProvider></I18nProvider>);
}

test('late responses cannot replace the newest selected time range', async () => {
  const page = { items: [], total: 0, summary: { request_count: 2, success_count: 2, error_count: 0, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: 0 } };
  let release: (value: typeof page) => void = () => {};
  listLlmLogs.mockReset().mockImplementationOnce(() => new Promise((resolve) => { release = resolve; })).mockResolvedValue(page);
  const { container } = renderMonitor();
  await waitFor(() => expect(listLlmLogs).toHaveBeenCalledOnce());
  fireEvent.click(screen.getByRole('button', { name: /7/ }));
  const metric = () => container.querySelector('.monitor-metric-card.is-requests .monitor-metric-value');
  await waitFor(() => expect(metric()).toHaveTextContent('2'));
  await act(async () => release({ ...page, summary: { ...page.summary, request_count: 1 } }));
  expect(metric()).toHaveTextContent('2');
});

test('partial cost estimates show coverage and never call unpriced requests free', async () => {
  listLlmLogs.mockReset().mockResolvedValue({
    items: [{ id: 'unpriced', provider_name: 'Unknown provider', model_id: 'unknown', agent_id: 'agent', agent_name: 'Agent', created_at: '2026-12-03T00:00:00Z', input_tokens: 100, output_tokens: 20, raw_status: 'success', cost_usd: null }],
    total: 1500,
    summary: { request_count: 1500, success_count: 1500, error_count: 0, input_tokens: 100, output_tokens: 20, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: 0 },
  });
  renderMonitor();
  expect(await screen.findByText(/Covers 1\/1500 requests; 1 unpriced/)).toBeVisible();
  expect(screen.getAllByText('Price not configured').length).toBeGreaterThan(0);
  expect(listLlmLogs).toHaveBeenCalledWith(expect.objectContaining({ limit: 1000 }), expect.any(AbortSignal));
});

test('Monitor model scope keeps button semantics and has no axe violations', async () => {
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <MonitorPanel
          agents={[]}
          providers={[]}
          settings={settings}
          onSettingsSave={async (next) => next}
          onOpenMain={() => undefined}
          onBackToList={() => undefined}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const modelButton = await screen.findByRole('button', { name: /Provider.*model/ });
  expect(modelButton).toHaveAttribute('aria-pressed', 'false');
  expect(modelButton).not.toHaveAttribute('role', 'listitem');
  await waitFor(() => expect(modelButton).toBeInTheDocument());
  const a11y = await runA11yCheck(container);
  expect(a11y.violations).toHaveLength(0);
});
