impl super::SubagentHost {
    pub fn mcp_invoke(&self, args: &[&str], stop: &yi_tools::CancelFlag) -> Result<String, String> {
        match self.resolver.get().and_then(|resolver| resolver.mcp_read()) {
            Some(reader) => reader.invoke(args, stop),
            None => Err("mcp is unavailable in this session".to_owned()),
        }
    }
}
