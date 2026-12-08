/**
 * Agent Mode (M5, §10): LMArena's agent affordance is unverified on this
 * machine. Until a live probe proves it exists, this entry point throws the
 * exact honest error — never a simulated agent, never a silent downgrade.
 */

export class AgentModeUnsupported extends Error {
  constructor() {
    super('LMArena does not expose Agent Mode');
    this.name = 'AgentModeUnsupported';
  }
}

/** The only supported entry: refuse until probed-and-proven (§0 honesty). */
export async function runAgentMode(): Promise<never> {
  throw new AgentModeUnsupported();
}
