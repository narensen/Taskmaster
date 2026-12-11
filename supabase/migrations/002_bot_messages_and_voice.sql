-- Taskmaster Bot Messages & Cross-Device Text Sync (Voice Assistant Plan Phase 2)
-- Idempotent migration layered on top of 001_taskmaster_phone_bridge.sql.
-- Carries text-only chat messages, job milestones, asides, handoffs, and cards between
-- laptop daemon and paired phones via Supabase + Realtime. Audio never leaves the device.

create table if not exists public.tm_bot_messages (
  machine_id text not null references public.tm_machines(id) on delete cascade,
  message_key text not null,
  seq bigserial not null,
  bot_id text not null default 'taskmaster-pa',
  session_id text not null,
  role text not null check (role in ('user', 'assistant', 'aside', 'steer', 'milestone', 'handoff', 'system')),
  text text not null default '',
  card_json jsonb,
  via text not null default 'typed',
  created_at timestamptz not null default now(),
  primary key (machine_id, message_key)
);

create index if not exists idx_tm_bot_messages_catchup
  on public.tm_bot_messages(machine_id, seq asc);

create index if not exists idx_tm_bot_messages_bot
  on public.tm_bot_messages(machine_id, bot_id, seq desc);

alter table public.tm_bot_messages enable row level security;

drop policy if exists "paired phones read bot messages" on public.tm_bot_messages;
create policy "paired phones read bot messages"
  on public.tm_bot_messages for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones insert bot messages" on public.tm_bot_messages;
create policy "paired phones insert bot messages"
  on public.tm_bot_messages for insert
  to authenticated
  with check (public.is_paired_for_machine(machine_id));

do $$
begin
  begin
    execute 'alter publication supabase_realtime add table public.tm_bot_messages';
  exception
    when duplicate_object then null;
    when undefined_object then null;
  end;
end $$;
