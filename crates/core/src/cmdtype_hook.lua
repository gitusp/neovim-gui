local chan = ...
local group = vim.api.nvim_create_augroup("neovim_gui", {})
local stack = {}
local sent = ""
local leaving = false
local function send(cmdtype)
	sent = cmdtype
	vim.rpcnotify(chan, "neovim_gui_cmdtype", cmdtype)
end
vim.api.nvim_create_autocmd("CmdlineEnter", {
	group = group,
	callback = function()
		stack[#stack + 1] = vim.v.event.cmdtype
		send(stack[#stack])
	end,
})
vim.api.nvim_create_autocmd("CmdlineLeave", {
	group = group,
	callback = function()
		stack[#stack] = nil
		leaving = #stack == 0
		send(stack[#stack] or "")
	end,
})
vim.api.nvim_create_autocmd("ModeChanged", {
	group = group,
	callback = function()
		if vim.v.event.new_mode:sub(1, 1) ~= "c" then
			leaving = false
		end
	end,
})
local scheduled = false
vim.uv.new_prepare():start(function()
	if scheduled or leaving or #stack > 0 then
		return
	end
	if vim.api.nvim_get_mode().mode:sub(1, 1) ~= "c" then
		if sent ~= "" then
			send("")
		end
	elseif sent == "" then
		scheduled = true
		vim.schedule(function()
			scheduled = false
			local cmdtype = vim.fn.getcmdtype()
			if cmdtype ~= sent then
				send(cmdtype)
			end
		end)
	end
end)
