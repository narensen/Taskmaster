-- Taskmaster <-> Phone Supabase Relay Migration
-- Run once in the Supabase Dashboard SQL Editor or via Supabase CLI / psql.
-- Idempotent: safe to re-run without dropping existing paired devices or data.

create extension if not exists pgcrypto;

-- 1. Registered Taskmaster desktop/laptop daemons
create table if not exists public.tm_machines (
  id text primary key,
  name text not null,
  hostname text not null default '',
  project text not null default '',
  version text not null default '',
  online boolean not null default false,
  last_seen_at timestamptz not null default now(),
  summary_json jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now()
);

-- 2. Paired phones authorized for a machine
create table if not exists public.tm_paired_phones (
  id text primary key,
  machine_id text not null references public.tm_machines(id) on delete cascade,
  user_id uuid not null references auth.users(id) on delete cascade,
  label text not null default 'Phone',
  created_at timestamptz not null default now(),
  last_seen_at timestamptz,
  revoked_at timestamptz,
  unique (machine_id, user_id)
);

create index if not exists idx_tm_paired_phones_user
  on public.tm_paired_phones(user_id, machine_id)
  where revoked_at is null;

-- 3. One-time hashed pairing offers (never readable from client RLS)
create table if not exists public.tm_pairing_offers (
  code_hash text primary key,
  machine_id text not null references public.tm_machines(id) on delete cascade,
  label text not null default 'Phone',
  expires_at timestamptz not null,
  used_at timestamptz,
  used_by uuid references auth.users(id) on delete set null,
  created_at timestamptz not null default now()
);

-- Older offers lack a recipient and must be regenerated.
alter table public.tm_pairing_offers add column if not exists
  intended_user_id uuid references auth.users(id) on delete cascade;

-- 4. Active and recent runs synced from each laptop daemon
create table if not exists public.tm_runs (
  machine_id text not null references public.tm_machines(id) on delete cascade,
  run_id text not null,
  project text not null default '',
  phase text not null default '',
  active boolean not null default false,
  title text not null default '',
  prompt text not null default '',
  error text,
  spent_usd double precision not null default 0,
  pending_approvals integer not null default 0,
  summary_json jsonb not null default '{}'::jsonb,
  detail_json jsonb not null default '{}'::jsonb,
  updated_at timestamptz not null default now(),
  primary key (machine_id, run_id)
);

create index if not exists idx_tm_runs_machine_updated
  on public.tm_runs(machine_id, updated_at desc);

-- 5. Computer control state + latest desktop screenshot pointer
create table if not exists public.tm_computer_state (
  machine_id text primary key references public.tm_machines(id) on delete cascade,
  enabled boolean not null default false,
  mode text not null default 'host',
  active_session_id text,
  screen_path text,
  screen_hash text,
  screen_updated_at timestamptz,
  sessions_json jsonb not null default '[]'::jsonb,
  updated_at timestamptz not null default now()
);

-- 6. Pending approvals and human-intervention prompts awaiting phone/desktop reply
create table if not exists public.tm_interactions (
  machine_id text not null references public.tm_machines(id) on delete cascade,
  interaction_id text not null,
  kind text not null,
  title text not null,
  message text not null default '',
  source_id text not null default '',
  payload_json jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now(),
  primary key (machine_id, interaction_id)
);

-- 7. Commands queued by a paired phone and executed by tm-daemon on the laptop
create table if not exists public.tm_commands (
  id uuid primary key default gen_random_uuid(),
  machine_id text not null references public.tm_machines(id) on delete cascade,
  user_id uuid not null default auth.uid() references auth.users(id) on delete cascade,
  kind text not null,
  payload_json jsonb not null default '{}'::jsonb,
  status text not null default 'pending' check (status in ('pending', 'running', 'done', 'failed')),
  result_json jsonb,
  error text,
  created_at timestamptz not null default now(),
  started_at timestamptz,
  completed_at timestamptz
);

create index if not exists idx_tm_commands_pending
  on public.tm_commands(machine_id, created_at asc)
  where status = 'pending';

-- 8. Personal User Memories synced privately across sessions & devices (no secrets/tokens)
create table if not exists public.tm_user_memories (
  machine_id text not null references public.tm_machines(id) on delete cascade,
  memory_id text not null,
  category text not null default 'fact',
  content text not null,
  pinned boolean not null default false,
  importance integer not null default 3,
  source text not null default 'user',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  primary key (machine_id, memory_id)
);

create index if not exists idx_tm_user_memories_machine_updated
  on public.tm_user_memories(machine_id, pinned desc, importance desc, updated_at desc);

-- 9. Unified cloud state namespaces (usage, notifications, routines, settings, skills, errorography, swarms, meetings)
create table if not exists public.tm_cloud_state (
  machine_id text not null references public.tm_machines(id) on delete cascade,
  namespace text not null,
  state_json jsonb not null default '{}'::jsonb,
  updated_at timestamptz not null default now(),
  primary key (machine_id, namespace)
);

-- Helper: true when the authenticated Supabase user is actively paired to `target_machine_id`.
create or replace function public.is_paired_for_machine(target_machine_id text)
returns boolean
language sql
stable
security definer
set search_path = public
as $$
  select exists (
    select 1
    from public.tm_paired_phones p
    where p.machine_id = target_machine_id
      and p.user_id = auth.uid()
      and p.revoked_at is null
  );
$$;

-- RPC: allow only the intended phone account to redeem a daemon-generated one-time pairing code.
create or replace function public.claim_phone_pairing(
  p_machine_id text,
  p_code text,
  p_label text default 'Phone'
)
returns jsonb
language plpgsql
security definer
set search_path = public, extensions
as $$
declare
  v_uid uuid := auth.uid();
  v_hash text;
  v_phone_id text;
  v_label text;
begin
  if v_uid is null then
    raise exception 'authentication required to pair a phone';
  end if;

  v_hash := encode(extensions.digest(convert_to(trim(p_code), 'UTF8'), 'sha256'), 'hex');
  update public.tm_pairing_offers
    set used_at = now(),
        used_by = v_uid
  where code_hash = v_hash
    and machine_id = p_machine_id
    and intended_user_id = v_uid
    and used_at is null
    and expires_at > now();

  if not found then
    raise exception 'pairing code is invalid, already used, or expired';
  end if;

  v_label := left(coalesce(nullif(trim(p_label), ''), 'Phone'), 60);
  update public.tm_paired_phones
    set label = v_label, last_seen_at = now(), revoked_at = null
    where machine_id = p_machine_id and user_id = v_uid and revoked_at is not null
    returning id into v_phone_id;
  if not found then
    raise exception 'no pending phone for this account';
  end if;

  return jsonb_build_object(
    'ok', true,
    'machine_id', p_machine_id,
    'phone_id', v_phone_id
  );
end;
$$;

grant execute on function public.is_paired_for_machine(text) to authenticated;
grant execute on function public.claim_phone_pairing(text, text, text) to authenticated;

-- Enable Row-Level Security on every table
alter table public.tm_machines enable row level security;
alter table public.tm_paired_phones enable row level security;
alter table public.tm_pairing_offers enable row level security;
alter table public.tm_runs enable row level security;
alter table public.tm_computer_state enable row level security;
alter table public.tm_interactions enable row level security;
alter table public.tm_commands enable row level security;
alter table public.tm_user_memories enable row level security;
alter table public.tm_cloud_state enable row level security;

-- Strict RLS policies for paired phone users (`sb_publishable_...` alone sees 0 rows)
drop policy if exists "paired phones read machines" on public.tm_machines;
create policy "paired phones read machines"
  on public.tm_machines for select
  to authenticated
  using (public.is_paired_for_machine(id));

drop policy if exists "paired user reads own pairings" on public.tm_paired_phones;
create policy "paired user reads own pairings"
  on public.tm_paired_phones for select
  to authenticated
  using (user_id = auth.uid() and revoked_at is null);

drop policy if exists "paired phones read runs" on public.tm_runs;
create policy "paired phones read runs"
  on public.tm_runs for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones read computer state" on public.tm_computer_state;
create policy "paired phones read computer state"
  on public.tm_computer_state for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones read interactions" on public.tm_interactions;
create policy "paired phones read interactions"
  on public.tm_interactions for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones read own commands" on public.tm_commands;
create policy "paired phones read own commands"
  on public.tm_commands for select
  to authenticated
  using (user_id = auth.uid() and public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones insert commands" on public.tm_commands;
create policy "paired phones insert commands"
  on public.tm_commands for insert
  to authenticated
  with check (user_id = auth.uid() and public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones read user memories" on public.tm_user_memories;
create policy "paired phones read user memories"
  on public.tm_user_memories for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones write user memories" on public.tm_user_memories;
create policy "paired phones write user memories"
  on public.tm_user_memories for all
  to authenticated
  using (public.is_paired_for_machine(machine_id))
  with check (public.is_paired_for_machine(machine_id));

drop policy if exists "paired phones read cloud state" on public.tm_cloud_state;
create policy "paired phones read cloud state"
  on public.tm_cloud_state for select
  to authenticated
  using (public.is_paired_for_machine(machine_id));

-- Private Storage bucket for Computer screenshots / run captures
insert into storage.buckets (id, name, public, file_size_limit, allowed_mime_types)
values (
  'taskmaster-screens',
  'taskmaster-screens',
  false,
  10485760,
  array['image/png', 'image/jpeg', 'image/webp']
)
on conflict (id) do nothing;

drop policy if exists "paired phones read machine screens" on storage.objects;
create policy "paired phones read machine screens"
  on storage.objects for select
  to authenticated
  using (
    bucket_id = 'taskmaster-screens'
    and public.is_paired_for_machine(split_part(name, '/', 1))
  );

-- Enable Realtime notifications for live phone sync
do $$
declare
  tbl text;
begin
  foreach tbl in array array[
    'tm_machines',
    'tm_runs',
    'tm_computer_state',
    'tm_interactions',
    'tm_commands',
    'tm_user_memories',
    'tm_cloud_state'
  ] loop
    begin
      execute format('alter publication supabase_realtime add table public.%I', tbl);
    exception
      when duplicate_object then null;
      when undefined_object then null;
    end;
  end loop;
end $$;
