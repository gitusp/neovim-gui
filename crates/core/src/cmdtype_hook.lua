local chan = ...
local group = vim.api.nvim_create_augroup("neovim_gui_cmdtype", {})
local stack = {}
vim.api.nvim_create_autocmd("CmdlineEnter", {
	group = group,
	callback = function()
		stack[#stack + 1] = vim.v.event.cmdtype
		vim.rpcnotify(chan, "neovim_gui_cmdtype", stack[#stack])
	end,
})
vim.api.nvim_create_autocmd("CmdlineLeave", {
	group = group,
	callback = function()
		stack[#stack] = nil
		vim.rpcnotify(chan, "neovim_gui_cmdtype", stack[#stack] or "")
	end,
})
