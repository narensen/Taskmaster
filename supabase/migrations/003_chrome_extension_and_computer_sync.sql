-- Taskmaster Chrome Extension & Live Computer Sync (Migration 003)
-- Idempotent migration layered on top of 001_taskmaster_phone_bridge.sql
-- and 002_bot_messages_and_voice.sql.
-- Adds dedicated Chrome Extension + Computer capabilities columns on
-- tm_computer_state, speeds up session message catch-up, and ensures
-- Realtime covers computer status, cloud state, bot messages, and commands.

alter table public.tm_computer_state
  add column if not exists chrome_extension_json jsonb not null default '{}'::jsonb;

alter table public.tm_computer_state
  add column if not exists capabilities_json jsonb not null default '{}'::jsonb;

create index if not exists idx_tm_bot_messages_session_seq
  on public.tm_bot_messages(machine_id, session_id, seq asc);

create index if not exists idx_tm_commands_machine_created
  on public.tm_commands(machine_id, created_at desc);

do $$
declare
  tbl text;
begin
  foreach tbl in array array[
    'tm_computer_state',
    'tm_cloud_state',
    'tm_bot_messages',
    'tm_interactions',
    'tm_commands'
  ] loop
    begin
      execute format('alter publication supabase_realtime add table public.%I', tbl);
    exception
      when duplicate_object then null;
      when undefined_object then null;
    end;
  end loop;
end $$;
