CREATE TRIGGER w32_fail_jobs BEFORE INSERT ON delayed_jobs FOR EACH ROW WHEN (NEW.tag = 'DeveloperKey#manage_external_tools_on_shard') EXECUTE FUNCTION w32_fail('P0001');
