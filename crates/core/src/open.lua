local paths = ...
local function open()
	vim.api.nvim_exec_autocmds("User", { pattern = "NeovimGuiOpen", data = { paths = paths }, modeline = false })
end
if vim.v.vim_did_enter == 1 then
	open()
else
	vim.api.nvim_create_autocmd("VimEnter", { once = true, callback = open })
end
