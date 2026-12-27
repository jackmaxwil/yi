impl super::SubagentHost {
    pub fn mcp_invoke(&self, args: &[String]) -> Result<String, String> {
        let Some(resolver) = self.resolver.get() else {
            return Err("mcp is unavailable in this session".to_owned());
        };
        resolver.mcp_invoke(args)
    }
}
