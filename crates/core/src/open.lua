local pattern, paths = ...
local function fire()
	vim.api.nvim_exec_autocmds("User", { pattern = pattern, data = { paths = paths }, modeline = false })
end
if vim.v.vim_did_enter == 1 then
	fire()
else
	vim.api.nvim_create_autocmd("VimEnter", { once = true, callback = fire })
end
