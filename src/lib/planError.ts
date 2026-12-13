import { get } from 'svelte/store';
import { t } from 'svelte-i18n';
import type { PlanError, StepPhase } from '#lib/types.ts';

const PHASE_TITLE_KEYS: Record<StepPhase, string> = {
    ON_RUNTIME_INSTALL: 'executors.phases.on_runtime_install_title',
    ON_GAME_INSTALL: 'executors.phases.on_game_install_title',
    ON_GAME_START: 'executors.phases.on_game_start_title',
    ON_MULTIPLAYER_LOBBY_CHANGE: 'executors.phases.on_mp_change_title',
    ON_GAME_CLOSE: 'executors.phases.on_game_close_title',
    ON_GAME_UNINSTALL: 'executors.phases.on_game_uninstall_title',
    ON_RUNTIME_UNINSTALL: 'executors.phases.on_runtime_uninstall_title'
};

/**
 * Turns a failed plan step, Rust `PlanError`, into a message over several lines
 * Executor, phase, step number and field, what was written there and what went wrong
 * @param executorName: string name of the executor
 * @param error: PlanError error of the plan
 * @return string message
 */
export function formatPlanError(executorName: string, error: PlanError): string {
    const tr = get(t);
    const phase = tr(PHASE_TITLE_KEYS[error.phase] ?? error.phase);

    const location =
        error.step != null
            ? tr('run.plan_error.location_step', {
                values: { phase, step: error.step, field: tr(`run.plan_error.field_${error.field}`) }
            })
            : error.envVar != null
                ? tr('run.plan_error.location_env', { values: { phase, name: error.envVar } })
                : tr('run.plan_error.location_phase', { values: { phase } });

    const d = error.detail;
    let reason: string;
    switch (d.code) {
        case 'unknownPlaceholder':
            reason =
                d.suggestions.length > 0
                    ? tr('run.plan_error.unknown_placeholder_suggest', {
                        values: { placeholder: d.placeholder, suggestions: d.suggestions.join(', ') }
                    })
                    : tr('run.plan_error.unknown_placeholder', { values: { placeholder: d.placeholder } });
            break;
        case 'prefixDisabled':
            reason = tr('run.plan_error.prefix_disabled', { values: { placeholder: d.placeholder } });
            break;
        case 'runtimeIndexOutOfRange':
            reason = tr('run.plan_error.index_out_of_range', {
                values: { placeholder: d.placeholder, index: d.index, count: d.count }
            });
            break;
        case 'programNotFound':
            reason = tr('run.plan_error.program_not_found', { values: { path: d.path } });
            break;
        case 'runtimeIncomplete':
            reason = tr('run.plan_error.runtime_incomplete', { values: { path: d.path, runtime: d.runtimeId } });
            break;
        case 'commandFailed':
            reason = tr('run.plan_error.command_failed', {
                values: { program: d.program, code: d.exitCode ?? '-' }
            });
            if (d.stderr) {
                reason += '\n' + tr('run.plan_error.output', { values: { output: d.stderr } });
            }
            break;
        case 'io':
            reason = tr('run.plan_error.io', { values: { path: d.path, message: d.message } });
            break;
        case 'noGameStep':
            reason = tr('run.plan_error.no_game_step');
            break;
    }

    return [
        tr('run.plan_error.title', { values: { executor: executorName } }),
        location,
        error.template ? tr('run.plan_error.template', { values: { template: error.template } }) : null,
        reason
    ].filter((line) => line != null).join('\n');
}
