-- Run only in an isolated test database with auth.uid() backed by test.uid.
begin;
insert into auth.users(id) values ('00000000-0000-0000-0000-000000000001'), ('00000000-0000-0000-0000-000000000002');
insert into public.tm_machines(id, name) values ('fixture', 'Laptop');
insert into public.tm_paired_phones(id, machine_id, user_id, revoked_at)
values ('reserved-id', 'fixture', '00000000-0000-0000-0000-000000000001', now());
insert into public.tm_pairing_offers(code_hash, machine_id, intended_user_id, expires_at)
select encode(extensions.digest(code, 'sha256'), 'hex'), 'fixture',
  '00000000-0000-0000-0000-000000000001', expires
from (values ('expired', now() - interval '1 minute'), ('valid', now() + interval '1 minute')) as offers(code, expires);

grant usage on schema auth to authenticated;
grant select on public.tm_machines, public.tm_pairing_offers to authenticated;
set local role authenticated;
do $$
declare
  result jsonb;
begin
  perform set_config('test.uid', '00000000-0000-0000-0000-000000000002', true);
  begin
    perform public.claim_phone_pairing('fixture', 'valid');
    raise exception 'wrong account accepted' using errcode = 'XX000';
  exception when raise_exception then null;
  end;
  perform set_config('test.uid', '00000000-0000-0000-0000-000000000001', true);
  assert not public.is_paired_for_machine('fixture');
  assert not exists (select 1 from public.tm_machines);
  assert not exists (select 1 from public.tm_pairing_offers);
  begin
    perform public.claim_phone_pairing('fixture', 'expired');
    raise exception 'expired offer accepted' using errcode = 'XX000';
  exception when raise_exception then null;
  end;
  result := public.claim_phone_pairing('fixture', 'valid');
  assert result->>'phone_id' = 'reserved-id';
  assert public.is_paired_for_machine('fixture');
  assert exists (select 1 from public.tm_machines where id = 'fixture');
  assert not exists (select 1 from public.tm_pairing_offers);
end;
$$;
reset role;
update public.tm_paired_phones set revoked_at = now() where id = 'reserved-id';
set local role authenticated;
do $$
begin
  begin
    perform public.claim_phone_pairing('fixture', 'valid');
    raise exception 'consumed offer accepted' using errcode = 'XX000';
  exception when raise_exception then null;
  end;
  assert not public.is_paired_for_machine('fixture');
  assert not exists (select 1 from public.tm_machines);
  assert not exists (select 1 from public.tm_pairing_offers);
end;
$$;
rollback;
