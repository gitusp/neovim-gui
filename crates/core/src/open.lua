local paths = ...
local function open()
	if #vim.api.nvim_get_autocmds({ event = "User", pattern = "NeovimGuiOpen" }) == 0 then
		vim.notify("neovim-gui: define a User NeovimGuiOpen autocmd to open files", vim.log.levels.WARN)
		return
	end
	vim.api.nvim_exec_autocmds("User", { pattern = "NeovimGuiOpen", data = { paths = paths } })
end
if vim.v.vim_did_enter == 1 then
	open()
else
	vim.api.nvim_create_autocmd("VimEnter", { once = true, callback = open })
end
