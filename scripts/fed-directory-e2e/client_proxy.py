"""Expose A's client endpoint to the host without giving A federation egress."""
import asyncio


async def copy(reader, writer):
    while chunk := await reader.read(65536):
        writer.write(chunk)
        await writer.drain()
    writer.write_eof()


async def relay(client_reader, client_writer):
    server_writer = None
    try:
        server_reader, server_writer = await asyncio.open_connection("a.test", 8008)
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(copy(client_reader, server_writer))
            tasks.create_task(copy(server_reader, client_writer))
    finally:
        client_writer.close()
        if server_writer:
            server_writer.close()


async def main():
    async with await asyncio.start_server(relay, "0.0.0.0", 8008) as server:
        await server.serve_forever()


asyncio.run(main())
