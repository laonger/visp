export interface SlashCommand {
  name: string
  description: string
  usage: string
  /** Frontend-only commands execute locally; daemon commands send as UserInput text */
  handler: 'local' | 'daemon'
}

export const SLASH_COMMANDS: SlashCommand[] = [
  {
    name: '/clear',
    description: 'Clear all messages in the current session',
    usage: '/clear',
    handler: 'local',
  },
  {
    name: '/help',
    description: 'Show available commands and usage',
    usage: '/help',
    handler: 'local',
  },
  {
    name: '/new',
    description: 'Create a new session',
    usage: '/new',
    handler: 'local',
  },
  {
    name: '/list',
    description: 'List all sessions',
    usage: '/list',
    handler: 'local',
  },
  {
    name: '/init',
    description: 'Generate or update AGENTS.md for the current project',
    usage: '/init [focus...]',
    handler: 'daemon',
  },
  {
    name: '/init-agent',
    description: 'Create a template agent definition file in .visp/agents/',
    usage: '/init-agent <name>',
    handler: 'daemon',
  },
  {
    name: '/init-skill',
    description: 'Create a template skill file in .visp/skills/',
    usage: '/init-skill <name>',
    handler: 'daemon',
  },
  {
    name: '/model',
    description: 'Switch LLM model (no arg opens selector)',
    usage: '/model [name]',
    handler: 'local',
  },
  {
    name: '/temp',
    description: 'Set temperature (0.0-1.0)',
    usage: '/temp <n>',
    handler: 'local',
  },
  {
    name: '/sessions',
    description: 'Switch to a session by short ID',
    usage: '/sessions <id>',
    handler: 'local',
  },
]

/** Filter commands by prefix, used for autocomplete */
export function filterCommands(input: string): SlashCommand[] {
  if (!input.startsWith('/')) return []
  const lower = input.toLowerCase()
  return SLASH_COMMANDS.filter(c => c.name.startsWith(lower) || c.name.toLowerCase().startsWith(lower))
}
